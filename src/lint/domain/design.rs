mod body;
mod calls;
pub(super) mod discarded;
pub(super) mod mutation;
mod transitions;

use quote::ToTokens;

use super::{Findings, Level, Names, development_only, is_raw_primitive, type_name};
use crate::lint::{EffectLint, EffectScope, Imports, item_imports, resolve};
use syn::{
    Attribute, Block, FnArg, GenericArgument, ImplItem, Item, PathArguments, ReturnType, Signature,
    TraitItem, Type, Visibility, spanned::Spanned,
};

pub(super) fn check<'a>(
    syntax: &'a syn::File,
    names: &'a Names,
    findings: Findings<'a>,
) -> Findings<'a> {
    let mut lint = Design {
        names,
        effects: EffectLint {
            findings,
            imports: Vec::new(),
            own_elapsed: names.functions.contains_key("elapsed"),
            scope: EffectScope::Domain,
            bindings: Vec::new(),
            sorts: false,
        },
    };
    lint.module(&syntax.items);
    lint.effects.findings
}

struct Design<'a> {
    names: &'a Names,
    effects: EffectLint<'a, 'a>,
}

pub(super) fn production(attrs: &[Attribute]) -> bool {
    !attrs
        .iter()
        .any(|attr| development_only(attr) || attr.path().is_ident("test"))
}

fn visible(vis: &Visibility) -> bool {
    !matches!(vis, Visibility::Inherited)
}

fn primitive(ty: &Type) -> bool {
    match ty {
        Type::Reference(r) => primitive(&r.elem),
        _ => type_name(ty).is_some_and(|name| is_raw_primitive(&name)),
    }
}

fn type_arg(part: &syn::PathSegment, index: usize) -> Option<&Type> {
    let PathArguments::AngleBracketed(args) = &part.arguments else {
        return None;
    };
    let GenericArgument::Type(ty) = args.args.get(index)? else {
        return None;
    };
    Some(ty)
}

fn erased(ty: &Type, imports: &[Imports]) -> bool {
    match ty {
        Type::Reference(r) => erased(&r.elem, imports),
        Type::TraitObject(obj) => obj.bounds.iter().any(|bound| {
            let syn::TypeParamBound::Trait(t) = bound else {
                return false;
            };
            resolve(&t.path, imports)
                .last()
                .is_some_and(|name| name == "Error")
        }),
        Type::Path(path) => {
            let resolved = resolve(&path.path, imports);
            match resolved.as_slice() {
                [lib, name] if lib == "anyhow" && name == "Error" => true,
                [lib, name] if lib == "eyre" && name == "Report" => true,
                [.., name] if matches!(name.as_str(), "Box" | "Arc" | "Rc") => path
                    .path
                    .segments
                    .last()
                    .and_then(|part| type_arg(part, 0))
                    .is_some_and(|inner| erased(inner, imports)),
                _ => false,
            }
        }
        _ => false,
    }
}

impl<'a> Design<'a> {
    fn warn(&mut self, node: &impl Spanned, rule: &'static str, message: &str) {
        self.effects
            .findings
            .emit(Level::Warning, node.span(), rule, message.into());
    }

    fn field(&mut self, field: &syn::Field, owner: &syn::Ident) {
        if let Type::Path(path) = &field.ty
            && let Some(part) = path.path.segments.last()
            && part.ident == "Option"
            && let Some(inner) = type_arg(part, 0)
            && matches!(
                type_name(inner).as_deref(),
                Some(
                    "Vec"
                        | "VecDeque"
                        | "LinkedList"
                        | "HashMap"
                        | "HashSet"
                        | "BTreeMap"
                        | "BTreeSet"
                        | "BinaryHeap"
                )
            )
        {
            self.warn(
                &field.ty,
                "domain-optional-collection",
                "Consider an empty collection unless absence has a distinct meaning",
            );
        }
        if let Some(name) = &field.ident {
            let ty = match &field.ty {
                Type::Reference(r) => r.elem.as_ref(),
                ty => ty,
            };
            let tag = match name.to_string().as_str() {
                "event_type" | "event_kind" | "command_type" | "command_kind" | "event"
                | "command" => true,
                "kind" | "r#type" => {
                    owner.to_string().ends_with("Event") || owner.to_string().ends_with("Command")
                }
                _ => false,
            };
            if tag && matches!(type_name(ty).as_deref(), Some("String" | "str")) {
                self.warn(
                    name,
                    "domain-untyped-event",
                    "Use an enum for the event or command kind",
                );
            }
        }
    }

    fn module(&mut self, items: &'a [Item]) {
        // An inline module has its own import namespace.
        self.effects.imports = vec![item_imports(items)];
        for item in items {
            match item {
                Item::Mod(m) if production(&m.attrs) => {
                    if let Some((_, children)) = &m.content {
                        let outer = std::mem::take(&mut self.effects.imports);
                        self.module(children);
                        self.effects.imports = outer;
                    }
                }
                Item::Struct(s) if production(&s.attrs) => {
                    let mut options = 0;
                    let mut state = None;
                    for field in s.fields.iter().filter(|f| production(&f.attrs)) {
                        self.field(field, &s.ident);
                        if visible(&field.vis) {
                            self.warn(
                                &field.vis,
                                "domain-public-field",
                                "Keep fields private and expose domain operations",
                            );
                        }
                        if type_name(&field.ty).as_deref() == Some("Option") {
                            options += 1;
                        }
                        if let Some(name) = &field.ident
                            && (name == "state" || name == "status" || name == "phase")
                            && type_name(&field.ty).is_some_and(|t| self.names.enums.contains(&t))
                        {
                            state = Some(name);
                        }
                    }
                    if options > 0
                        && let Some(state) = state
                    {
                        self.warn(
                            state,
                            "domain-state-option",
                            "Move each optional field into the states that need it",
                        );
                    } else if options > 1 {
                        self.warn(
                            &s.ident,
                            "domain-multiple-options",
                            "Consider an enum if the optional fields represent exclusive states",
                        );
                    }
                }
                Item::Enum(e) if production(&e.attrs) => {
                    for variant in e.variants.iter().filter(|v| production(&v.attrs)) {
                        for field in variant.fields.iter().filter(|f| production(&f.attrs)) {
                            self.field(field, &e.ident);
                        }
                    }
                }
                Item::Type(t) if production(&t.attrs) && primitive(&t.ty) => {
                    self.warn(
                        &t.ident,
                        "domain-primitive-alias",
                        "A type alias does not distinguish domain values. Consider a newtype",
                    );
                }
                Item::Fn(f) if production(&f.attrs) => {
                    self.function(&f.sig, Some(&f.block), visible(&f.vis), None);
                }
                Item::Impl(i) if production(&i.attrs) => self.implementation(i),
                Item::Trait(t) if production(&t.attrs) => {
                    for member in &t.items {
                        if let TraitItem::Fn(f) = member
                            && production(&f.attrs)
                        {
                            self.function(&f.sig, f.default.as_ref(), visible(&t.vis), None);
                            if let Some(block) = &f.default {
                                self.partial_update(&f.sig, block, None);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn implementation(&mut self, item: &'a syn::ItemImpl) {
        let owner = type_name(&item.self_ty);
        let newtype = owner
            .as_ref()
            .is_some_and(|n| self.names.newtypes.contains(n));
        if newtype
            && let Some((None, path, _)) = &item.trait_
            && let Some(part) = path.segments.last()
            && matches!(
                part.ident.to_string().as_str(),
                "DerefMut" | "AsMut" | "BorrowMut"
            )
        {
            self.effects.findings.report(
                part.ident.span(),
                "domain-mutable-access",
                "Mutable trait access can bypass newtype validation",
            );
        }
        if newtype && let Some(expr) = transitions::unchecked_conversion(item) {
            self.warn(
                expr,
                "domain-unchecked-try-from",
                "This conversion wraps its input directly. Consider validating it first",
            );
        }
        // Serde discards a serializer or an access object after an error.
        let serde = item.trait_.as_ref().is_some_and(|(_, path, _)| {
            path.segments.last().is_some_and(|part| {
                let name = part.ident.to_string();
                name.starts_with("Serialize") || name.ends_with("Access")
            })
        });
        for member in &item.items {
            let ImplItem::Fn(f) = member else { continue };
            if !production(&f.attrs) {
                continue;
            }
            let public = item.trait_.is_none() && visible(&f.vis);
            self.function(&f.sig, Some(&f.block), public, owner.as_deref());
            let discarded = owner.as_ref().is_some_and(|owner| {
                let method = (owner.clone(), f.sig.ident.to_string());
                item.trait_.is_none()
                    && !matches!(f.vis, Visibility::Public(_))
                    && self.names.discarded.contains(&method)
            });
            if !serde && !discarded {
                self.partial_update(&f.sig, &f.block, owner.as_deref());
            }
            if !public {
                continue;
            }
            if f.sig.ident.to_string().starts_with("set_")
                && f.sig
                    .receiver()
                    .is_some_and(|r| r.reference.is_some() && r.mutability.is_some())
            {
                self.warn(
                    &f.sig.ident,
                    "domain-public-setter",
                    "Consider a domain operation instead of a public setter",
                );
            }
            if newtype
                && f.sig.receiver().is_some()
                && let ReturnType::Type(_, ty) = &f.sig.output
                && let Type::Reference(r) = &**ty
                && r.mutability.is_some()
                && primitive(&r.elem)
            {
                self.effects.findings.report(
                    r.span(),
                    "domain-mutable-access",
                    "Returning a mutable primitive reference can bypass newtype validation",
                );
            }
        }
    }

    fn function(
        &mut self,
        sig: &Signature,
        body: Option<&'a Block>,
        public: bool,
        owner: Option<&str>,
    ) {
        if let Some(token) = sig.asyncness {
            self.warn(
                &token,
                "domain-async",
                "Move asynchronous work into an adapter",
            );
        }
        if public {
            let mut previous = None;
            for input in &sig.inputs {
                let FnArg::Typed(arg) = input else { continue };
                if !production(&arg.attrs) {
                    continue;
                }
                let ty = arg.ty.to_token_stream().to_string();
                if previous.as_ref() == Some(&ty) {
                    self.warn(&arg.pat,"domain-swappable-arguments","Adjacent parameters have the same type. Consider distinct role types or named fields");
                }
                previous = Some(ty);
                if primitive(&arg.ty) {
                    self.warn(
                        &arg.ty,
                        "domain-primitive-argument",
                        "Consider a domain type for this public parameter",
                    );
                }
            }
        }
        if let ReturnType::Type(_, ty) = &sig.output
            && let Type::Path(path) = &**ty
            && let Some(part) = path.path.segments.last()
        {
            let resolved = resolve(&path.path, &self.effects.imports);
            if resolved.last().is_some_and(|n| n == "Result") {
                let default_erased =
                    matches!(resolved.as_slice(), [lib, _] if lib == "anyhow" || lib == "eyre");
                self.result_error(ty, type_arg(part, 1), public, default_erased);
            }
        }
        if let Some(block) = body {
            body::check(self, block, public && sig.receiver().is_some(), owner);
            calls::check(self, block, &sig.ident.to_string(), owner);
            self.effects.visit_body(sig, block);
        }
    }

    fn partial_update(&mut self, sig: &Signature, body: &'a Block, owner: Option<&str>) {
        if let ReturnType::Type(_, ty) = &sig.output
            && let Type::Path(path) = &**ty
            && resolve(&path.path, &self.effects.imports)
                .last()
                .is_some_and(|name| name == "Result")
            // A method with a shared borrow can write through a lock guard.
            && sig.receiver().is_some_and(|r| r.reference.is_some())
            && let Some(write) = mutation::before_failure(body, self.names, owner)
        {
            self.warn(
                write,
                "domain-mutation-before-error",
                "A later error may leave self partially updated. Validate before writing",
            );
        }
    }

    fn result_error(
        &mut self,
        result: &Type,
        error: Option<&Type>,
        public: bool,
        default_erased: bool,
    ) {
        if let Some(err) = error {
            let inner = match err {
                Type::Reference(r) => r.elem.as_ref(),
                _ => err,
            };
            if matches!(type_name(inner).as_deref(), Some("String" | "str")) {
                self.warn(
                    err,
                    "domain-string-error",
                    "Return a typed domain error instead of a string",
                );
            }
        }
        if public && error.map_or(default_erased, |err| erased(err, &self.effects.imports)) {
            self.warn(
                error.unwrap_or(result),
                "domain-erased-error",
                "Expose a concrete domain error so callers can distinguish failures",
            );
        }
    }
}
