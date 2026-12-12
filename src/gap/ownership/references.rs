use std::collections::{BTreeMap, BTreeSet};

use syn::{
    BinOp, Block, Expr, Fields, FnArg, GenericParam, Item, Pat, ReturnType, Signature, Stmt, Type,
    UseTree,
    ext::IdentExt,
    visit::{self, Visit},
};

type Name = Vec<String>;

#[derive(Clone, Default)]
pub(in crate::gap) struct Aliases {
    names: BTreeMap<String, Vec<Import>>,
    globs: Vec<Import>,
}

#[derive(Clone)]
pub(super) struct Import {
    pub path: Name,
    pub visibility: syn::Visibility,
}

impl Aliases {
    fn add_tree(&mut self, tree: &UseTree, prefix: &[String], visibility: &syn::Visibility) {
        let target = |ident: &syn::Ident| {
            if ident == "self" && !prefix.is_empty() {
                prefix.to_vec()
            } else {
                [prefix, &[ident.unraw().to_string()]].concat()
            }
        };
        match tree {
            UseTree::Path(path) => self.add_tree(&path.tree, &target(&path.ident), visibility),
            UseTree::Group(group) => {
                for item in &group.items {
                    self.add_tree(item, prefix, visibility);
                }
            }
            UseTree::Name(name) => {
                let path = target(&name.ident);
                if let Some(alias) = path.last() {
                    self.add_name(alias.clone(), path, visibility);
                }
            }
            UseTree::Rename(rename) => self.add_name(
                rename.rename.unraw().to_string(),
                target(&rename.ident),
                visibility,
            ),
            UseTree::Glob(_) => self.globs.push(Import {
                path: prefix.to_vec(),
                visibility: visibility.clone(),
            }),
        }
    }

    fn add_name(&mut self, alias: String, path: Name, visibility: &syn::Visibility) {
        self.names.entry(alias).or_default().push(Import {
            path,
            visibility: visibility.clone(),
        });
    }

    pub(super) fn named(&self, alias: &str) -> &[Import] {
        self.names.get(alias).map_or(&[], Vec::as_slice)
    }

    pub(super) fn globs(&self) -> &[Import] {
        &self.globs
    }

    pub(in crate::gap) fn add_use(&mut self, item: &syn::ItemUse) {
        if item.leading_colon.is_some() {
            self.add_tree(&item.tree, &["::".into()], &item.vis);
        } else {
            self.add_tree(&item.tree, &[], &item.vis);
        }
    }

    pub(in crate::gap) fn unique(&self, alias: &str) -> Option<&[String]> {
        let (first, rest) = self.named(alias).split_first()?;
        rest.iter()
            .all(|alias| alias.path == first.path)
            .then_some(first.path.as_slice())
    }

    fn contains(&self, alias: &str) -> bool {
        self.names.contains_key(alias)
    }
}

pub(super) fn imports(items: &[Item]) -> Aliases {
    let mut aliases = Aliases::default();
    for item in items {
        if let Item::Use(item) = item {
            aliases.add_use(item);
        }
    }
    aliases
}

pub(super) enum Reference {
    Path(Name),
    Method { receiver: TypeFact, name: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReceiverMode {
    Value,
    Shared,
    Mutable,
}

pub(super) fn explicit_receiver(receiver: &syn::Receiver) -> Option<ReceiverMode> {
    if receiver.colon_token.is_some() {
        return None;
    }
    Some(if receiver.reference.is_none() {
        ReceiverMode::Value
    } else if receiver.mutability.is_some() {
        ReceiverMode::Mutable
    } else {
        ReceiverMode::Shared
    })
}

#[derive(Clone)]
pub(super) enum TypeFact {
    Nominal {
        path: Name,
        mode: ReceiverMode,
    },
    Field {
        owner: Box<TypeFact>,
        field: String,
    },
    Borrow {
        value: Box<TypeFact>,
        mode: ReceiverMode,
    },
    Returned(Name),
}

/// Only named Rust types and a single explicit reference are assumed here.
/// Tuples, generic parameters and deref coercions need a type checker.
pub(super) fn named_type(ty: &Type) -> Option<(Name, ReceiverMode)> {
    let (ty, mode) = match ty {
        Type::Reference(reference) => (
            reference.elem.as_ref(),
            if reference.mutability.is_some() {
                ReceiverMode::Mutable
            } else {
                ReceiverMode::Shared
            },
        ),
        ty => (ty, ReceiverMode::Value),
    };
    let Type::Path(path) = ty else { return None };
    if path.qself.is_some() || path.path.leading_colon.is_some() || !lifetime_arguments(&path.path)
    {
        return None;
    }
    let path = path
        .path
        .segments
        .iter()
        .map(|segment| segment.ident.unraw().to_string())
        .collect();
    Some((path, mode))
}

pub(super) fn lifetime_arguments(path: &syn::Path) -> bool {
    path.segments
        .iter()
        .all(|segment| match &segment.arguments {
            syn::PathArguments::None => true,
            syn::PathArguments::AngleBracketed(arguments) => arguments
                .args
                .iter()
                .all(|argument| matches!(argument, syn::GenericArgument::Lifetime(_))),
            syn::PathArguments::Parenthesized(_) => false,
        })
}

pub(super) struct FunctionFacts {
    pub references: Vec<Reference>,
    pub result: Option<TypeFact>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Namespace {
    Value,
    Type,
}

impl Namespace {
    pub(super) fn other(self) -> Self {
        match self {
            Self::Value => Self::Type,
            Self::Type => Self::Value,
        }
    }
}

#[derive(Default)]
struct Scope {
    values: BTreeSet<String>,
    types: BTreeSet<String>,
    imports: Aliases,
    typed: BTreeMap<String, TypeFact>,
}

impl Scope {
    fn declare(&mut self, namespace: Namespace, name: &syn::Ident) {
        match namespace {
            Namespace::Value => &mut self.values,
            Namespace::Type => &mut self.types,
        }
        .insert(name.unraw().to_string());
    }

    fn shadows(&self, namespace: &Namespace, name: &str) -> bool {
        match namespace {
            Namespace::Value => self.values.contains(name),
            Namespace::Type => self.types.contains(name),
        }
    }

    fn bind(&mut self, pattern: &Pat, fact: Option<TypeFact>) {
        struct Bindings<'a>(&'a mut Scope);
        impl<'ast> Visit<'ast> for Bindings<'_> {
            fn visit_pat_ident(&mut self, ident: &'ast syn::PatIdent) {
                let name = ident.ident.unraw().to_string();
                self.0.typed.remove(&name);
                self.0.values.insert(name);
                visit::visit_pat_ident(self, ident);
            }
        }
        Bindings(self).visit_pat(pattern);
        let pattern = match pattern {
            Pat::Type(typed) => typed.pat.as_ref(),
            pattern => pattern,
        };
        if let (Pat::Ident(ident), Some(fact)) = (pattern, fact)
            && ident.by_ref.is_none()
            && ident.subpat.is_none()
        {
            self.typed.insert(ident.ident.unraw().to_string(), fact);
        }
    }
}

struct References<'a> {
    scopes: Vec<Scope>,
    references: Vec<Reference>,
    self_type: Option<&'a [String]>,
    local_module_depth: usize,
    typed_floor: usize,
}

pub(super) fn references(
    signature: &Signature,
    body: &Block,
    self_type: Option<&[String]>,
    local_module_depth: usize,
) -> FunctionFacts {
    let mut collector = References {
        scopes: vec![],
        references: vec![],
        self_type,
        local_module_depth,
        typed_floor: 0,
    };
    let result = collector.visit_function(signature, body);
    FunctionFacts {
        references: collector.references,
        result,
    }
}

impl References<'_> {
    fn scope<T>(&mut self, body: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(Scope::default());
        let result = body(self);
        self.scopes.pop();
        result
    }

    fn bind(&mut self, pattern: &Pat, inferred: Option<TypeFact>) {
        let fact = match pattern {
            Pat::Type(typed) => self.type_fact(&typed.ty),
            _ => inferred,
        };
        self.scopes
            .last_mut()
            .expect("a function scope")
            .bind(pattern, fact);
    }

    fn visit_function(&mut self, signature: &Signature, body: &Block) -> Option<TypeFact> {
        let old_floor = self.typed_floor;
        self.typed_floor = self.scopes.len();
        let result = self.scope(|this| {
            for generic in &signature.generics.params {
                let (namespace, identifier) = match generic {
                    GenericParam::Type(parameter) => (Namespace::Type, &parameter.ident),
                    GenericParam::Const(parameter) => (Namespace::Value, &parameter.ident),
                    GenericParam::Lifetime(_) => continue,
                };
                this.scopes
                    .last_mut()
                    .expect("function scope")
                    .declare(namespace, identifier);
            }
            for input in &signature.inputs {
                match input {
                    FnArg::Typed(argument) => {
                        let fact = this.type_fact(&argument.ty);
                        this.bind(&argument.pat, fact);
                    }
                    FnArg::Receiver(receiver) => {
                        if let (Some(path), Some(mode)) =
                            (this.self_type, explicit_receiver(receiver))
                        {
                            let parameters = this.scopes.last_mut().expect("a function scope");
                            parameters.values.insert("self".to_owned());
                            parameters.typed.insert(
                                "self".to_owned(),
                                TypeFact::Nominal {
                                    path: path.to_vec(),
                                    mode,
                                },
                            );
                        }
                    }
                }
            }
            let result = match &signature.output {
                // An async invocation yields a future, not the declared payload.
                ReturnType::Type(_, ty) if signature.asyncness.is_none() => this.type_fact(ty),
                _ => None,
            };
            this.visit_block(body);
            result
        });
        self.typed_floor = old_floor;
        result
    }

    fn type_fact(&self, ty: &Type) -> Option<TypeFact> {
        let (path, mode) = named_type(ty)?;
        Some(TypeFact::Nominal {
            path: self.lexical_path(path, Namespace::Type)?,
            mode,
        })
    }

    fn expression_fact(&self, expression: &Expr) -> Option<TypeFact> {
        match expression {
            Expr::Paren(paren) => self.expression_fact(&paren.expr),
            Expr::Group(group) => self.expression_fact(&group.expr),
            Expr::Path(path) if path.qself.is_none() && path.path.leading_colon.is_none() => {
                let name = path.path.get_ident()?.unraw().to_string();
                self.scopes[self.typed_floor..]
                    .iter()
                    .rev()
                    .find(|scope| scope.values.contains(&name))?
                    .typed
                    .get(&name)
                    .cloned()
            }
            Expr::Reference(reference) => Some(TypeFact::Borrow {
                value: Box::new(self.expression_fact(&reference.expr)?),
                mode: if reference.mutability.is_some() {
                    ReceiverMode::Mutable
                } else {
                    ReceiverMode::Shared
                },
            }),
            Expr::Field(field) => Some(TypeFact::Field {
                owner: Box::new(self.expression_fact(&field.base)?),
                field: match &field.member {
                    syn::Member::Named(name) => name.unraw().to_string(),
                    syn::Member::Unnamed(index) => index.index.to_string(),
                },
            }),
            Expr::Struct(value)
                if value.qself.is_none()
                    && value.path.leading_colon.is_none()
                    && lifetime_arguments(&value.path) =>
            {
                let path = value
                    .path
                    .segments
                    .iter()
                    .map(|part| part.ident.unraw().to_string())
                    .collect();
                Some(TypeFact::Nominal {
                    path: self.lexical_path(path, Namespace::Type)?,
                    mode: ReceiverMode::Value,
                })
            }
            Expr::Call(call) => {
                let Expr::Path(function) = call.func.as_ref() else {
                    return None;
                };
                if function.qself.is_some()
                    || function.path.leading_colon.is_some()
                    || !lifetime_arguments(&function.path)
                {
                    return None;
                }
                let path: Name = function
                    .path
                    .segments
                    .iter()
                    .map(|part| part.ident.unraw().to_string())
                    .collect();
                let namespace = if path.len() == 1 {
                    Namespace::Value
                } else {
                    Namespace::Type
                };
                Some(TypeFact::Returned(self.lexical_path(path, namespace)?))
            }
            _ => None,
        }
    }

    fn lexical_path(&self, mut parts: Name, namespace: Namespace) -> Option<Name> {
        let first = parts.first()?;
        if first == "Self" {
            return self.module_path([self.self_type?, &parts[1..]].concat());
        }
        if matches!(first.as_str(), "crate" | "self" | "super") {
            return self.module_path(parts);
        }
        for scope in self.scopes.iter().rev() {
            if scope.shadows(&namespace, first) {
                return None;
            }
            if scope.imports.contains(first) {
                let mut seen = BTreeSet::new();
                loop {
                    let first = &parts[0];
                    if !scope.imports.contains(first) {
                        break;
                    }
                    if !seen.insert(first.clone()) {
                        return None;
                    }
                    let imported = scope.imports.unique(first)?;
                    let rooted = imported.first() == Some(first);
                    parts = [imported, &parts[1..]].concat();
                    if rooted {
                        break;
                    }
                }
                return self.module_path(parts);
            }
            // A glob in a block can introduce a binding which shadows an
            // enclosing name. Without resolving it, do not guess that name.
            if !scope.imports.globs.is_empty() {
                return None;
            }
        }
        self.module_path(parts)
    }

    fn module_path(&self, mut path: Name) -> Option<Name> {
        if self.local_module_depth > 0 && path.first().is_none_or(|head| head != "crate") {
            let parents = path.iter().take_while(|part| *part == "super").count();
            if parents < self.local_module_depth {
                // A function-local module has no crate-level symbol path.
                return None;
            }
            path.drain(..self.local_module_depth);
            if parents == self.local_module_depth {
                path.insert(0, "self".into());
            }
        }
        Some(path)
    }

    fn condition(&mut self, expression: &Expr) {
        match expression {
            Expr::Binary(binary) if matches!(binary.op, BinOp::And(_)) => {
                self.condition(&binary.left);
                self.condition(&binary.right);
            }
            Expr::Let(binding) => {
                self.visit_expr(&binding.expr);
                self.bind(&binding.pat, None);
            }
            _ => self.visit_expr(expression),
        }
    }
}

impl<'ast> Visit<'ast> for References<'_> {
    fn visit_block(&mut self, block: &'ast Block) {
        self.scope(|this| {
            // Rust block items and imports are visible throughout the block.
            for statement in &block.stmts {
                let Stmt::Item(item) = statement else {
                    continue;
                };
                let scope = this.scopes.last_mut().expect("block scope");
                let (namespace, identifier) = match item {
                    Item::Use(item) => {
                        scope.imports.add_use(item);
                        continue;
                    }
                    Item::Fn(item) => (Namespace::Value, &item.sig.ident),
                    Item::Const(item) => (Namespace::Value, &item.ident),
                    Item::Static(item) => (Namespace::Value, &item.ident),
                    Item::Mod(item) => (Namespace::Type, &item.ident),
                    Item::Struct(item) => {
                        if !matches!(item.fields, Fields::Named(_)) {
                            scope.declare(Namespace::Value, &item.ident);
                        }
                        (Namespace::Type, &item.ident)
                    }
                    Item::Enum(item) => (Namespace::Type, &item.ident),
                    Item::Type(item) => (Namespace::Type, &item.ident),
                    Item::Union(item) => (Namespace::Type, &item.ident),
                    Item::Trait(item) => (Namespace::Type, &item.ident),
                    Item::TraitAlias(item) => (Namespace::Type, &item.ident),
                    Item::ExternCrate(item) => (
                        Namespace::Type,
                        item.rename.as_ref().map_or(&item.ident, |(_, name)| name),
                    ),
                    _ => continue,
                };
                scope.declare(namespace, identifier);
            }
            visit::visit_block(this, block);
        });
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        self.visit_function(&function.sig, &function.block);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let Some((_, items)) = &module.content else {
            return;
        };
        let mut nested = Self {
            scopes: vec![Scope {
                imports: imports(items),
                ..Scope::default()
            }],
            references: Vec::new(),
            self_type: None,
            local_module_depth: self.local_module_depth + 1,
            typed_floor: 0,
        };
        for item in items {
            nested.visit_item(item);
        }
        self.references.extend(nested.references);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        visit::visit_local(self, local);
        let inferred = local
            .init
            .as_ref()
            .and_then(|init| self.expression_fact(&init.expr));
        self.bind(&local.pat, inferred);
    }

    fn visit_expr_path(&mut self, expression: &'ast syn::ExprPath) {
        if expression.qself.is_none() && expression.path.leading_colon.is_none() {
            let parts: Name = expression
                .path
                .segments
                .iter()
                .map(|part| part.ident.unraw().to_string())
                .collect();
            let namespace = if parts.len() == 1 {
                Namespace::Value
            } else {
                Namespace::Type
            };
            if let Some(path) = self.lexical_path(parts, namespace) {
                self.references.push(Reference::Path(path));
            }
        }
        visit::visit_expr_path(self, expression);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if let Expr::Path(receiver) = call.receiver.as_ref()
            && receiver.path.is_ident("self")
            && let Some(ty) = self.self_type
        {
            self.references.push(Reference::Path(
                [ty, &[call.method.unraw().to_string()]].concat(),
            ));
        } else if let Some(receiver) = self.expression_fact(&call.receiver) {
            self.references.push(Reference::Method {
                receiver,
                name: call.method.unraw().to_string(),
            });
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_closure(&mut self, expression: &'ast syn::ExprClosure) {
        self.scope(|this| {
            for argument in &expression.inputs {
                this.bind(argument, None);
            }
            this.visit_expr(&expression.body);
        });
    }

    fn visit_expr_if(&mut self, expression: &'ast syn::ExprIf) {
        self.scope(|this| {
            this.condition(&expression.cond);
            this.visit_block(&expression.then_branch);
        });
        if let Some((_, alternative)) = &expression.else_branch {
            self.visit_expr(alternative);
        }
    }

    fn visit_expr_while(&mut self, expression: &'ast syn::ExprWhile) {
        self.scope(|this| {
            this.condition(&expression.cond);
            this.visit_block(&expression.body);
        });
    }

    fn visit_expr_for_loop(&mut self, expression: &'ast syn::ExprForLoop) {
        self.visit_expr(&expression.expr);
        self.scope(|this| {
            this.bind(&expression.pat, None);
            this.visit_block(&expression.body);
        });
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.scope(|this| {
            this.bind(&arm.pat, None);
            if let Some((_, guard)) = &arm.guard {
                this.condition(guard);
            }
            this.visit_expr(&arm.body);
        });
    }
}
