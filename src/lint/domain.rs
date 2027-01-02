// Adapted from willinckii/asa-next-prototype, packages/asa-domain/tests/domain_lint.rs.
use super::{
    Diagnostic, Findings, Level, development_only,
    policy::{self, Policy},
};
use quote::ToTokens;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use syn::{
    ImplItem, ItemImpl, ItemMod, ItemStruct, Meta, Token, Type, TypePath, Visibility,
    punctuated::Punctuated,
    spanned::Spanned,
    visit::{self, Visit},
};

mod design;
mod persistence;

pub(super) enum Checks {
    Types,
    Design,
    Persistence,
}

type Report = Result<Vec<Diagnostic>, Box<dyn Error>>;

fn collect(dir: &Path, paths: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect(&path, paths)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            paths.push(path);
        }
    }
    Ok(())
}

pub(super) fn sources(path: &str, checks: Checks, policy: &mut Policy) -> Report {
    let writers = match checks {
        Checks::Persistence => persistence::writers(&policy.state_tables)?,
        Checks::Types | Checks::Design => Vec::new(),
    };
    let mut paths = Vec::new();
    if Path::new(path).is_dir() {
        collect(Path::new(path), &mut paths).map_err(|e| format!("{path}: {e}"))?;
        paths.sort();
    } else {
        paths.push(PathBuf::from(path));
    }
    let mut parsed = Vec::new();
    let mut excluded = Vec::new();
    for path in paths {
        let file = path.display().to_string();
        let source = fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
        let syntax = syn::parse_file(&source).map_err(|e| format!("{file}: {e}"))?;
        development_files(&path, &syntax, &mut excluded);
        parsed.push((path, file, source, syntax));
    }
    let mut files = Vec::new();
    let mut names = Names::default();
    for (path, file, source, syntax) in parsed {
        if !syntax.attrs.iter().any(development_only)
            && !excluded.iter().any(|module| path.starts_with(module))
        {
            names.visit_file(&syntax);
            files.push((file, source, syntax));
        }
    }
    if matches!(checks, Checks::Design) {
        // A method can write through another one, so repeat until nothing is added.
        loop {
            let known = names.mutators.len();
            for (_, _, syntax) in &files {
                let found = design::mutation::mutators(syntax, &names);
                names.mutators.extend(found);
            }
            if names.mutators.len() == known {
                break;
            }
        }
        names.discarded = design::discarded::methods(files.iter().map(|(_, _, f)| f), &names);
    }
    let constants = match checks {
        Checks::Persistence => {
            persistence::shared(files.iter().map(|(_, _, f)| f), &policy.state_tables)
        }
        Checks::Types | Checks::Design => Default::default(),
    };
    let mut diagnostics = Vec::new();
    for (file, source, syntax) in files {
        let findings = Findings {
            file: &file,
            diagnostics: Vec::new(),
        };
        let result = match checks {
            Checks::Types => {
                let mut lint = DomainLint {
                    names: &names.newtypes,
                    findings,
                };
                lint.visit_file(&syntax);
                lint.findings
            }
            Checks::Design => design::check(&syntax, &names, findings),
            Checks::Persistence => {
                let path = fs::canonicalize(&file).map_err(|e| format!("{file}: {e}"))?;
                persistence::check(
                    &syntax,
                    &path,
                    &policy.state_tables,
                    &writers,
                    &constants,
                    findings,
                )
            }
        };
        policy.scan(
            &file,
            &source,
            match checks {
                Checks::Types => policy::TYPES,
                Checks::Design => policy::DESIGN,
                Checks::Persistence => policy::PERSISTENCE,
            },
        );
        diagnostics.extend(result.diagnostics);
    }
    Ok(diagnostics)
}

/// List the files and directories of modules such as `#[cfg(test)] mod tests;`.
fn development_files(file: &Path, syntax: &syn::File, excluded: &mut Vec<PathBuf>) {
    fn modules(
        items: &[syn::Item],
        dir: &Path,
        parent: &Path,
        development: bool,
        excluded: &mut Vec<PathBuf>,
    ) {
        for item in items {
            let syn::Item::Mod(module) = item else {
                continue;
            };
            let name = module.ident.to_string();
            let name = name.trim_start_matches("r#");
            let development = development || module.attrs.iter().any(development_only);
            if let Some((_, items)) = &module.content {
                modules(items, &dir.join(name), parent, development, excluded);
            } else if development {
                let path = module.attrs.iter().find_map(|attr| match &attr.meta {
                    Meta::NameValue(v) if v.path.is_ident("path") => match &v.value {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(path),
                            ..
                        }) => Some(parent.join(path.value())),
                        _ => None,
                    },
                    _ => None,
                });
                match path {
                    Some(path) => excluded.push(path),
                    None => {
                        excluded.push(dir.join(format!("{name}.rs")));
                        excluded.push(dir.join(name));
                    }
                }
            }
        }
    }
    let parent = file.parent().unwrap_or(Path::new(""));
    let dir = match file.file_stem().and_then(|stem| stem.to_str()) {
        Some("lib" | "main" | "mod") | None => parent.to_owned(),
        Some(stem) => parent.join(stem),
    };
    modules(&syntax.items, &dir, parent, false, excluded);
}

#[derive(Default)]
struct Names {
    newtypes: BTreeSet<String>,
    enums: BTreeSet<String>,
    /// Field types by owner. `None` marks owners that disagree.
    fields: BTreeMap<(String, String), Option<String>>,
    functions: BTreeMap<String, Vec<Function>>,
    /// Methods that write to `self`, by owner.
    mutators: BTreeSet<(String, String)>,
    /// Methods whose object is always thrown away when they fail, by owner.
    discarded: BTreeSet<(String, String)>,
    /// What the fields of each struct hold.
    parts: BTreeMap<String, BTreeSet<Part>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Type(String),
    MutableBorrow,
    /// A type parameter, which can stand for a mutable borrow.
    Parameter,
}

struct Function {
    owner: Option<String>,
    method: bool,
    /// Names and types, without the receiver.
    params: Vec<(String, String)>,
    /// Whether it only returns success or failure.
    verdict: bool,
}

/// Whether this is `bool` or a `Result` without a value.
fn verdict(output: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = output else {
        return false;
    };
    let Type::Path(path) = &**ty else {
        return false;
    };
    path.path.segments.last().is_some_and(|part| {
        part.ident == "bool"
            || part.ident == "Result"
                && matches!(&part.arguments, syn::PathArguments::AngleBracketed(args)
                    if matches!(args.args.first(), Some(syn::GenericArgument::Type(Type::Tuple(t)))
                        if t.elems.is_empty()))
    })
}

impl Names {
    fn field(&self, owner: &str, name: &str) -> Option<&str> {
        self.fields
            .get(&(owner.to_owned(), name.to_owned()))?
            .as_deref()
    }

    /// Whether every scanned function that a call can mean returns a verdict.
    fn verdict(&self, name: &str, args: usize) -> bool {
        let mut found = self
            .functions
            .get(name)
            .into_iter()
            .flatten()
            .filter(|f| f.params.len() == args)
            .peekable();
        found.peek().is_some() && found.all(|f| f.verdict)
    }

    /// Whether a value of this struct holds everything that its methods change.
    fn owns_its_data(&self, owner: &str) -> bool {
        let Some(own) = self.parts.get(owner) else {
            return false;
        };
        // The argument for a parameter of another type is among the parts of its user.
        if own.contains(&Part::Parameter) {
            return false;
        }
        let mut seen = BTreeSet::from([owner]);
        let mut open = vec![own];
        // Other owners of an Arc or Rc can read what changes behind its lock.
        let (mut shared, mut locked) = (false, false);
        while let Some(parts) = open.pop() {
            for part in parts {
                match part {
                    Part::MutableBorrow => return false,
                    Part::Parameter => {}
                    Part::Type(name) => {
                        shared |= matches!(name.as_str(), "Arc" | "Rc");
                        locked |= matches!(name.as_str(), "Mutex" | "RwLock" | "RefCell");
                        if shared && locked {
                            return false;
                        }
                        if seen.insert(name) {
                            open.extend(self.parts.get(name));
                        }
                    }
                }
            }
        }
        true
    }

    fn function(&mut self, sig: &syn::Signature, owner: Option<String>) {
        let params = sig.inputs.iter().filter_map(|input| {
            let syn::FnArg::Typed(arg) = input else {
                return None;
            };
            let name = match &*arg.pat {
                syn::Pat::Ident(name) => name.ident.to_string(),
                _ => String::new(),
            };
            Some((name, arg.ty.to_token_stream().to_string()))
        });
        let function = Function {
            owner,
            method: sig.receiver().is_some(),
            params: params.collect(),
            verdict: verdict(&sig.output),
        };
        self.functions
            .entry(sig.ident.to_string())
            .or_default()
            .push(function);
    }
}

impl<'ast> Visit<'ast> for Names {
    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        if item.attrs.iter().any(development_only) {
            return;
        }
        let owner = item.ident.to_string();
        if raw_field(item).is_some() {
            self.newtypes.insert(owner.clone());
        }
        let mut parts = Parts {
            parameters: item.generics.type_params().map(|p| &p.ident).collect(),
            found: BTreeSet::new(),
        };
        parts.visit_fields(&item.fields);
        self.parts
            .entry(owner.clone())
            .or_default()
            .append(&mut parts.found);
        for (index, field) in item.fields.iter().enumerate() {
            let name = field
                .ident
                .as_ref()
                .map_or_else(|| index.to_string(), ToString::to_string);
            let ty = design::mutation::field_type(&field.ty);
            self.fields
                .entry((owner.clone(), name))
                .and_modify(|known| {
                    if *known != ty {
                        *known = None;
                    }
                })
                .or_insert(ty);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if design::production(&item.attrs) {
            self.function(&item.sig, None);
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        if item.attrs.iter().any(development_only) {
            return;
        }
        for member in &item.items {
            if let ImplItem::Fn(f) = member
                && design::production(&f.attrs)
            {
                self.function(&f.sig, type_name(&item.self_ty));
            }
        }
        visit::visit_item_impl(self, item);
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        if item.attrs.iter().any(development_only) {
            return;
        }
        for member in &item.items {
            if let syn::TraitItem::Fn(f) = member
                && design::production(&f.attrs)
            {
                self.function(&f.sig, Some(item.ident.to_string()));
            }
        }
        visit::visit_item_trait(self, item);
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if !item.attrs.iter().any(development_only) {
            self.enums.insert(item.ident.to_string());
        }
    }

    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if !item.attrs.iter().any(development_only) {
            visit::visit_item_mod(self, item);
        }
    }
}

struct Parts<'a> {
    parameters: BTreeSet<&'a syn::Ident>,
    found: BTreeSet<Part>,
}

impl<'ast> Visit<'ast> for Parts<'_> {
    fn visit_type_reference(&mut self, ty: &'ast syn::TypeReference) {
        struct Lock(bool);
        impl<'ast> Visit<'ast> for Lock {
            fn visit_path_segment(&mut self, part: &'ast syn::PathSegment) {
                self.0 |=
                    part.ident == "Mutex" || part.ident == "RwLock" || part.ident == "RefCell";
                visit::visit_path_segment(self, part);
            }
        }
        // Nothing is written through a shared borrow, except behind a lock.
        let mut lock = Lock(false);
        lock.visit_type_reference(ty);
        if ty.mutability.is_some() || lock.0 {
            self.found.insert(Part::MutableBorrow);
        }
    }

    fn visit_path_segment(&mut self, part: &'ast syn::PathSegment) {
        self.found.insert(if self.parameters.contains(&part.ident) {
            Part::Parameter
        } else {
            Part::Type(part.ident.to_string())
        });
        visit::visit_path_segment(self, part);
    }
}

struct DomainLint<'a> {
    names: &'a BTreeSet<String>,
    findings: Findings<'a>,
}

impl DomainLint<'_> {
    fn derives(&mut self, item: &ItemStruct) {
        let mut attrs = Vec::new();
        for attr in &item.attrs {
            flatten(&attr.meta, &mut Vec::new(), &mut attrs);
        }
        for (conditions, meta) in &attrs {
            let Meta::List(list) = meta else { continue };
            if !list.path.is_ident("derive") {
                continue;
            }
            let Ok(paths) =
                list.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            else {
                continue;
            };
            for part in paths.iter().filter_map(|path| path.segments.last()) {
                let bypass = part.ident == "Default"
                    || part.ident == "Deserialize"
                        && !attrs.iter().any(|(needed, meta)| {
                            serde_try_from(meta) && needed.iter().all(|c| conditions.contains(c))
                        });
                if bypass {
                    self.findings.report(
                        part.ident.span(),
                        "domain-derive",
                        format!(
                            "{}: derive({}) can bypass checked construction",
                            item.ident, part.ident
                        ),
                    );
                }
            }
        }
    }
}

/// Lists the attributes inside `cfg_attr` with the conditions that enable them.
fn flatten(meta: &Meta, conditions: &mut Vec<String>, attrs: &mut Vec<(Vec<String>, Meta)>) {
    if let Meta::List(list) = meta
        && list.path.is_ident("cfg_attr")
    {
        let mut nested = super::args(list).into_iter().flatten();
        if let Some(condition) = nested.next() {
            conditions.push(condition.to_token_stream().to_string());
            for attr in nested {
                flatten(&attr, conditions, attrs);
            }
            conditions.pop();
        }
    } else {
        attrs.push((conditions.clone(), meta.clone()));
    }
}

/// `#[serde(try_from = "...")]` makes the derived Deserialize call `TryFrom`.
fn serde_try_from(meta: &Meta) -> bool {
    matches!(meta, Meta::List(list) if list.path.is_ident("serde")
    && super::args(list).is_some_and(|args| {
        args.iter().any(|arg| matches!(arg, Meta::NameValue(v) if v.path.is_ident("try_from")))
    }))
}

/// A handwritten Deserialize can only refuse a value through a `serde::de::Error` constructor.
fn can_reject(item: &ItemImpl) -> bool {
    struct Rejection(bool);
    impl<'ast> Visit<'ast> for Rejection {
        fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
            self.0 |= node.path.segments.len() > 1
                && node.path.segments.last().is_some_and(|part| {
                    part.ident == "custom"
                        || part.ident == "invalid_value"
                        || part.ident == "invalid_length"
                });
            visit::visit_expr_path(self, node);
        }
    }
    let mut rejection = Rejection(false);
    rejection.visit_item_impl(item);
    rejection.0
}

impl<'ast> Visit<'ast> for DomainLint<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        if !item.attrs.iter().any(development_only) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if !item.attrs.iter().any(development_only) {
            visit::visit_item_enum(self, item);
        }
    }

    fn visit_variant(&mut self, item: &'ast syn::Variant) {
        if !item.attrs.iter().any(development_only) {
            visit::visit_variant(self, item);
        }
    }

    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        if item.attrs.iter().any(development_only) {
            return;
        }
        if let Some(field) = raw_field(item) {
            if !matches!(field.vis, Visibility::Inherited) {
                self.findings.report(
                    field.vis.span(),
                    "domain-private-field",
                    format!("{}: keep the raw field private", item.ident),
                );
            }
            self.derives(item);
            if field.ident.is_none() && matches!(field.vis, Visibility::Inherited) {
                return;
            }
        }
        visit::visit_item_struct(self, item);
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        if !field.attrs.iter().any(development_only) {
            RawTypes(&mut self.findings).visit_type(&field.ty);
        }
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        if item.attrs.iter().any(development_only) {
            return;
        }
        let Some(name) = type_name(&item.self_ty) else {
            return;
        };
        if !self.names.contains(&name) {
            return;
        }
        if let Some((_, path, _)) = &item.trait_ {
            if let Some(part) = path.segments.last()
                && matches!(
                    part.ident.to_string().as_str(),
                    "From" | "Default" | "Deserialize"
                )
                && !(part.ident == "Deserialize" && can_reject(item))
            {
                self.findings.report(
                    part.ident.span(),
                    "domain-impl",
                    format!(
                        "{name}: impl {} can bypass checked construction",
                        part.ident
                    ),
                );
            }
            return;
        }
        for member in &item.items {
            if let ImplItem::Fn(method) = member
                && !method.attrs.iter().any(development_only)
                && !matches!(method.vis, Visibility::Inherited)
                && method.sig.receiver().is_none()
                && let syn::ReturnType::Type(_, output) = &method.sig.output
                && let Some(result) = type_name(output)
                && (result == "Self" || result == name)
            {
                let method = &method.sig.ident;
                self.findings.report(
                    method.span(),
                    "domain-constructor",
                    format!("{name}::{method} returns {result} directly. Return a checked Result"),
                );
            }
        }
    }
}

struct RawTypes<'a, 'b>(&'a mut Findings<'b>);

impl<'ast> Visit<'ast> for RawTypes<'_, '_> {
    fn visit_type_path(&mut self, ty: &'ast TypePath) {
        if let Some(part) = ty.path.segments.last()
            && is_raw_primitive(&part.ident.to_string())
        {
            self.0.emit(
                Level::Warning,
                part.ident.span(),
                "domain-primitive",
                format!(
                    "Field uses raw type {}. Use a domain type for this value.",
                    part.ident
                ),
            );
        }
        visit::visit_type_path(self, ty);
    }
}

fn type_name(ty: &Type) -> Option<String> {
    let Type::Path(path) = ty else {
        return None;
    };
    path.path.segments.last().map(|part| part.ident.to_string())
}

fn raw_field(item: &ItemStruct) -> Option<&syn::Field> {
    let field = item.fields.iter().next()?;
    if item.fields.len() != 1 || field.attrs.iter().any(development_only) {
        return None;
    }
    is_raw_primitive(&type_name(&field.ty)?).then_some(field)
}

fn is_raw_primitive(name: &str) -> bool {
    matches!(
        name,
        "String"
            | "str"
            | "bool"
            | "char"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

// Read declarations directly to retain their locations, including optional,
// renamed, workspace-inherited and target-specific dependencies.
pub(super) fn dependencies(file: &str, policy: &mut Policy) -> Report {
    let source = fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let manifest = toml_edit::Document::parse(&source).map_err(|e| format!("{file}: {e}"))?;
    policy.scan(file, &source, policy::DEPS);
    let root = manifest.as_table();
    if !root.contains_key("package") {
        return Err(format!("{file}: expected a package manifest").into());
    }
    let targets = root
        .get("target")
        .and_then(|item| item.as_table_like())
        .into_iter()
        .flat_map(|table| table.iter())
        .filter_map(|(_, item)| item.as_table_like());
    let mut diagnostics = Vec::new();
    for table in std::iter::once(root as &dyn toml_edit::TableLike).chain(targets) {
        for kind in ["dependencies", "build-dependencies", "build_dependencies"] {
            let Some(deps) = table.get(kind).and_then(|item| item.as_table_like()) else {
                continue;
            };
            for (name, _) in deps.iter() {
                let start = deps
                    .key(name)
                    .and_then(|k| k.span())
                    .ok_or("missing dependency span")?
                    .start;
                let prefix = &source[..start];
                let mut lines = prefix.rsplit('\n');
                let column = lines.next().unwrap().chars().count() + 1;
                let rule = "domain-dependency";
                diagnostics.push(Diagnostic {
                    file: file.to_owned(),
                    line: prefix.bytes().filter(|&b| b == b'\n').count() + 1,
                    column,
                    rule,
                    message: format!("Move {kind} entry {name} out of the domain crate"),
                    level: Level::Error,
                });
            }
        }
    }
    Ok(diagnostics)
}

// Only this explicit target runs a build. Clippy provides the enum type
// information that a syntax-only wildcard check would lack.
pub(super) fn clippy(manifest: &str, policy: &mut Policy) -> Report {
    let root = Command::new("cargo")
        .args([
            "locate-project",
            "--workspace",
            "--message-format",
            "plain",
            "--manifest-path",
            manifest,
        ])
        .output()?;
    if !root.status.success() {
        return Err(String::from_utf8_lossy(&root.stderr).into_owned().into());
    }
    let workspace = String::from_utf8(root.stdout)?;
    let dir = Path::new(workspace.trim())
        .parent()
        .ok_or("missing workspace directory")?;
    let output = Command::new("cargo")
        .args([
            "clippy",
            "--lib",
            "--no-deps",
            "--message-format=json",
            "--manifest-path",
            manifest,
            "--",
            "--force-warn",
            "clippy::wildcard_enum_match_arm",
        ])
        .output()?;
    let mut files = BTreeMap::<PathBuf, Vec<Diagnostic>>::new();
    let mut errors = String::from_utf8_lossy(&output.stderr).into_owned();
    for line in String::from_utf8(output.stdout)?.lines() {
        let event: serde_json::Value = serde_json::from_str(line)?;
        let msg = &event["message"];
        if msg["level"] == "error" {
            errors.push_str(msg["rendered"].as_str().unwrap_or(line));
        }
        if msg["code"]["code"] != "clippy::wildcard_enum_match_arm" {
            continue;
        }
        let span = msg["spans"]
            .as_array()
            .and_then(|spans| spans.iter().find(|s| s["is_primary"] == true))
            .ok_or("missing Clippy span")?;
        let path = dir.join(span["file_name"].as_str().ok_or("missing Clippy path")?);
        files.entry(path.clone()).or_default().push(Diagnostic {
            file: path.display().to_string(),
            line: span["line_start"].as_u64().ok_or("missing Clippy line")? as usize,
            column: span["column_start"]
                .as_u64()
                .ok_or("missing Clippy column")? as usize,
            rule: "domain-wildcard",
            message: msg["message"]
                .as_str()
                .ok_or("missing Clippy message")?
                .to_owned(),
            level: Level::Error,
        });
    }
    if !output.status.success() {
        return Err(errors.into());
    }
    let mut result = Vec::new();
    for (path, diagnostics) in files {
        policy.scan(
            &path.to_string_lossy(),
            &fs::read_to_string(&path)?,
            policy::CLIPPY,
        );
        result.extend(diagnostics);
    }
    Ok(result)
}
