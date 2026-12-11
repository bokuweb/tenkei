use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::Deserialize;
use syn::{
    Item, ItemMod, Type,
    ext::IdentExt,
    spanned::Spanned,
    visit::{self, Visit},
};

use super::{
    Failure, Ownership, PackageInputs, ResolvedOwnership, SourceSnapshot, Span, WorkspaceInputs,
    references::{
        Aliases, ReceiverMode, Reference, TypeFact, explicit_receiver, imports, lifetime_arguments,
        named_type, references,
    },
};
use crate::gap::Position;

type Name = Vec<String>;

#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    #[serde(default)]
    name: String,
    manifest_path: PathBuf,
    targets: Vec<Target>,
}

#[derive(Deserialize, Ord, PartialOrd, PartialEq, Eq)]
struct Target {
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: Vec<String>,
    test: Option<bool>,
    src_path: PathBuf,
}

impl Metadata {
    fn load() -> Result<Self, Failure> {
        let output = Command::new("cargo")
            .args(["metadata", "--no-deps", "--format-version", "1"])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()?;
        if !output.status.success() {
            return Err(format!("load Cargo workspace metadata: {}", output.status).into());
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }
}

pub(super) fn workspace_inputs() -> Result<WorkspaceInputs, Failure> {
    let metadata = Metadata::load()?;
    let packages = metadata
        .packages
        .into_iter()
        .map(|package| {
            let tests = package
                .targets
                .into_iter()
                .filter_map(|target| {
                    if target.test == Some(false) {
                        return None;
                    }
                    if target.kind.iter().any(|kind| kind == "test") {
                        Some((Some(target.name), target.src_path))
                    } else if target.kind.iter().any(|kind| {
                        matches!(
                            kind.as_str(),
                            "lib" | "rlib" | "dylib" | "staticlib" | "cdylib" | "proc-macro"
                        )
                    }) {
                        Some((None, target.src_path))
                    } else {
                        None
                    }
                })
                .collect();
            (
                package.name,
                PackageInputs {
                    manifest: package.manifest_path,
                    tests,
                },
            )
        })
        .collect();
    Ok(WorkspaceInputs {
        root: metadata.workspace_root.canonicalize()?,
        packages,
        inputs: BTreeMap::new(),
    })
}

pub(super) fn resolve(owners: &Ownership, resolved: &mut ResolvedOwnership) -> Result<(), Failure> {
    let metadata = Metadata::load()?;
    let root = metadata.workspace_root.canonicalize()?;
    let packages: BTreeMap<_, _> = metadata
        .packages
        .into_iter()
        .map(|package| {
            let directory = package
                .manifest_path
                .parent()
                .ok_or("Cargo manifest has no parent")?;
            Ok((directory.canonicalize()?, package.targets))
        })
        .collect::<Result<_, Failure>>()?;

    let mut crates = BTreeMap::<PathBuf, Crate>::new();
    let mut detached = BTreeMap::<String, Crate>::new();
    for (file, scope) in &owners.0 {
        if scope.symbols.is_empty() {
            continue;
        }
        let selected = resolved.source(&root, file)?.canonical.clone();
        let (package, targets) = packages
            .iter()
            .filter(|(package, _)| selected.starts_with(package))
            .max_by_key(|(package, _)| package.components().count())
            .ok_or_else(|| format!("owned Rust source {file} has no Cargo package"))?;
        for target in targets {
            if crates.contains_key(&target.src_path) {
                continue;
            }
            let mut graph = Crate::default();
            if let Some(relative) = package_file(&root, package, &packages, &target.src_path) {
                let directory = root
                    .join(&relative)
                    .parent()
                    .ok_or("Cargo target has no source directory")?
                    .to_owned();
                Loader {
                    root: &root,
                    package,
                    packages: &packages,
                    resolved,
                    graph: &mut graph,
                    ancestors: BTreeSet::new(),
                }
                .load(&relative, &[], directory)?;
            }
            graph.index_typed_methods();
            crates.insert(target.src_path.clone(), graph);
        }

        let is_connected = crates.values().any(|graph| graph.files.contains(file));
        if !is_connected {
            let mut graph = Crate::default();
            let owner = resolved.source(&root, file)?;
            let ast = syn::parse_file(&owner.contents)
                .map_err(|error| format!("parse owned Rust source {file}: {error}"))?;
            graph.record(file, &[], &[], &ast.items);
            graph.index_typed_methods();
            detached.insert(file.clone(), graph);
        }
        for symbol in &scope.symbols {
            let symbol: Name = symbol.split("::").map(str::to_owned).collect();
            let entries: Vec<_> = crates
                .values()
                .chain(detached.get(file))
                .flat_map(|graph| {
                    graph
                        .units
                        .iter()
                        .enumerate()
                        .filter(|(_, unit)| unit.file == *file && unit.selector == symbol)
                        .map(move |(index, unit)| (graph, index, &unit.span))
                })
                .collect();
            let spans: BTreeSet<_> = entries.iter().map(|(_, _, span)| *span).collect();
            match spans.len() {
                0 => {
                    return Err(format!(
                        "owned Rust function {file}#{} was not found",
                        symbol.join("::")
                    )
                    .into());
                }
                1 => {}
                _ => {
                    return Err(format!(
                        "ambiguous owned Rust function {file}#{}",
                        symbol.join("::")
                    )
                    .into());
                }
            }
            for (graph, index, _) in entries {
                graph.include_references(index, resolved);
            }
        }
    }
    Ok(())
}

impl ResolvedOwnership {
    fn source(&mut self, root: &Path, file: &str) -> Result<&SourceSnapshot, Failure> {
        if !self.sources.contains_key(file) {
            self.sources
                .insert(file.to_owned(), SourceSnapshot::read(root, file)?);
        }
        Ok(&self.sources[file])
    }
}

/// Use the lexical source path for cargo-mutants and check the canonical path
/// against other Workspace members so a module cannot acquire another package.
fn package_file(
    root: &Path,
    package: &Path,
    packages: &BTreeMap<PathBuf, Vec<Target>>,
    path: &Path,
) -> Option<String> {
    let canonical = path.canonicalize().ok()?;
    let owner = packages
        .keys()
        .filter(|candidate| canonical.starts_with(candidate))
        .max_by_key(|candidate| candidate.components().count())?;
    if owner != package || !canonical.is_file() {
        return None;
    }
    let lexical = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in lexical.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(part.to_str()?),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

struct Loader<'a> {
    root: &'a Path,
    package: &'a Path,
    packages: &'a BTreeMap<PathBuf, Vec<Target>>,
    resolved: &'a mut ResolvedOwnership,
    graph: &'a mut Crate,
    ancestors: BTreeSet<PathBuf>,
}

impl Loader<'_> {
    fn load(&mut self, file: &str, name: &[String], directory: PathBuf) -> Result<(), Failure> {
        let source = self.resolved.source(self.root, file)?;
        if !self.ancestors.insert(source.canonical.clone()) {
            return Ok(());
        }
        let canonical = source.canonical.clone();
        let ast = syn::parse_file(&source.contents)
            .map_err(|error| format!("parse Rust source {file}: {error}"))?;
        self.graph.files.insert(file.to_owned());
        self.graph.record(file, name, &[], &ast.items);
        let source_dir = self
            .root
            .join(file)
            .parent()
            .ok_or("Rust module has no parent")?
            .to_owned();
        self.children(name, &directory, &source_dir, &ast.items)?;
        self.ancestors.remove(&canonical);
        Ok(())
    }

    fn children(
        &mut self,
        name: &[String],
        directory: &Path,
        path_directory: &Path,
        items: &[Item],
    ) -> Result<(), Failure> {
        for module in items.iter().filter_map(|item| match item {
            Item::Mod(module) => Some(module),
            _ => None,
        }) {
            let member = module.ident.unraw().to_string();
            let child = [name, std::slice::from_ref(&member)].concat();
            match module_child(module, &member, directory, path_directory) {
                Some(ModuleChild::Inline(items, nested)) => {
                    self.children(&child, &nested, &nested, items)?;
                }
                Some(ModuleChild::File(path, next_directory)) => {
                    if let Some(relative) =
                        package_file(self.root, self.package, self.packages, &path)
                    {
                        self.load(&relative, &child, next_directory)?;
                    }
                }
                None => {}
            }
        }
        Ok(())
    }
}

pub(in crate::gap) enum ModuleChild<'a> {
    Inline(&'a [Item], PathBuf),
    File(PathBuf, PathBuf),
}

pub(in crate::gap) fn module_child<'a>(
    module: &'a ItemMod,
    member: &str,
    directory: &Path,
    path_directory: &Path,
) -> Option<ModuleChild<'a>> {
    let explicit_path = module_path(module);
    if let Some((_, items)) = &module.content {
        let nested = explicit_path
            .as_deref()
            .map_or_else(|| directory.join(member), |path| path_directory.join(path));
        return Some(ModuleChild::Inline(items, nested));
    }
    let (path, next_directory) = if let Some(path) = explicit_path {
        let path = path_directory.join(path);
        let parent = path.parent()?.to_owned();
        if !path.is_file() {
            return None;
        }
        (path, parent)
    } else {
        let flat = directory.join(format!("{member}.rs"));
        let nested = directory.join(member);
        let index = nested.join("mod.rs");
        match (flat.is_file(), index.is_file()) {
            (true, false) => (flat, nested),
            (false, true) => (index, nested),
            _ => return None,
        }
    };
    Some(ModuleChild::File(path, next_directory))
}

fn module_path(module: &ItemMod) -> Option<String> {
    module.attrs.iter().find_map(|attribute| {
        if !attribute.path().is_ident("path") {
            return None;
        }
        let value = attribute.meta.require_name_value().ok()?;
        let syn::Expr::Lit(literal) = &value.value else {
            return None;
        };
        match &literal.lit {
            syn::Lit::Str(path) => Some(path.value()),
            _ => None,
        }
    })
}

struct Unit {
    file: String,
    selector: Name,
    span: Span,
    module: Name,
    references: Vec<Reference>,
    result: Option<TypeFact>,
    method: Option<Method>,
}

struct Method {
    receiver_mode: Option<ReceiverMode>,
    visible_in: Option<Name>,
}

impl Method {
    fn visible_from(&self, module: &[String]) -> bool {
        self.visible_in
            .as_ref()
            .is_some_and(|scope| module.starts_with(scope))
    }
}

enum TypeDeclaration {
    Concrete(BTreeMap<String, Field>),
    Alias(TypeFact),
    Opaque,
}

struct Field {
    fact: TypeFact,
    visible_in: Name,
}

fn lifetime_generics(generics: &syn::Generics) -> bool {
    generics
        .params
        .iter()
        .all(|parameter| matches!(parameter, syn::GenericParam::Lifetime(_)))
}

struct ResolvedType {
    path: Name,
    mode: ReceiverMode,
}

#[derive(Default)]
struct Crate {
    files: BTreeSet<String>,
    modules: BTreeMap<Name, Vec<Aliases>>,
    definitions: BTreeMap<Name, Vec<usize>>,
    typed_methods: BTreeMap<Name, Vec<usize>>,
    types: BTreeMap<Name, Vec<TypeDeclaration>>,
    units: Vec<Unit>,
}

struct Site<'a> {
    file: &'a str,
    module: &'a [String],
    prefix: &'a [String],
}

#[derive(Clone, Copy)]
struct Inherent<'a> {
    path: &'a [String],
    direct_receiver: bool,
    visibility: &'a syn::Visibility,
}

impl Crate {
    fn record(&mut self, file: &str, module: &[String], prefix: &[String], items: &[Item]) {
        let aliases = imports(items);
        self.modules
            .entry(module.to_vec())
            .or_default()
            .push(aliases.clone());
        let site = Site {
            file,
            module,
            prefix,
        };
        for item in items {
            match item {
                Item::Mod(nested) => {
                    if let Some((_, items)) = &nested.content {
                        let member = [nested.ident.unraw().to_string()];
                        self.record(
                            file,
                            &[module, &member].concat(),
                            &[prefix, &member].concat(),
                            items,
                        );
                    }
                }
                Item::Fn(function) => {
                    self.add(
                        &site,
                        &function.sig,
                        function.span(),
                        &function.block,
                        &[],
                        None,
                    );
                }
                Item::Struct(item) => {
                    let fields = item
                        .fields
                        .iter()
                        .enumerate()
                        .filter_map(|(index, field)| {
                            let (path, mode) = named_type(&field.ty)?;
                            let name = field.ident.as_ref().map_or_else(
                                || index.to_string(),
                                |ident| ident.unraw().to_string(),
                            );
                            Some((
                                name,
                                Field {
                                    fact: TypeFact::Nominal { path, mode },
                                    visible_in: visible_scope(module, &field.vis)?,
                                },
                            ))
                        })
                        .collect();
                    let declaration = if lifetime_generics(&item.generics) {
                        TypeDeclaration::Concrete(fields)
                    } else {
                        TypeDeclaration::Opaque
                    };
                    self.add_type(module, &item.ident, declaration);
                }
                Item::Enum(item) => {
                    let declaration = if lifetime_generics(&item.generics) {
                        TypeDeclaration::Concrete(BTreeMap::new())
                    } else {
                        TypeDeclaration::Opaque
                    };
                    self.add_type(module, &item.ident, declaration);
                }
                Item::Type(item) => {
                    let declaration = match named_type(&item.ty) {
                        Some((path, mode)) if lifetime_generics(&item.generics) => {
                            TypeDeclaration::Alias(TypeFact::Nominal { path, mode })
                        }
                        _ => TypeDeclaration::Opaque,
                    };
                    self.add_type(module, &item.ident, declaration);
                }
                Item::Impl(block) => {
                    let Type::Path(path) = block.self_ty.as_ref() else {
                        continue;
                    };
                    if path.qself.is_some() || path.path.leading_colon.is_some() {
                        continue;
                    }
                    let ty = path
                        .path
                        .segments
                        .iter()
                        .map(|part| part.ident.unraw().to_string())
                        .collect::<Vec<_>>();
                    let resolved_type = aliases
                        .unique(&ty[0])
                        .map_or_else(|| ty.clone(), |alias| [alias, &ty[1..]].concat());
                    for item in &block.items {
                        let syn::ImplItem::Fn(method) = item else {
                            continue;
                        };
                        let inherent = block.trait_.is_none().then_some(Inherent {
                            path: &resolved_type,
                            direct_receiver: lifetime_arguments(&path.path),
                            visibility: &method.vis,
                        });
                        self.add(
                            &site,
                            &method.sig,
                            method.span(),
                            &method.block,
                            &ty,
                            inherent,
                        );
                    }
                }
                Item::Trait(block) => {
                    let name = [block.ident.unraw().to_string()];
                    for item in &block.items {
                        let syn::TraitItem::Fn(method) = item else {
                            continue;
                        };
                        if let Some(body) = &method.default {
                            self.add(&site, &method.sig, method.span(), body, &name, None);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn add_type(&mut self, module: &[String], ident: &syn::Ident, declaration: TypeDeclaration) {
        self.types
            .entry([module, &[ident.unraw().to_string()]].concat())
            .or_default()
            .push(declaration);
    }

    fn add(
        &mut self,
        site: &Site<'_>,
        signature: &syn::Signature,
        location: proc_macro2::Span,
        body: &syn::Block,
        qualifier: &[String],
        inherent: Option<Inherent<'_>>,
    ) {
        let self_type = inherent.map(|method| method.path);
        let ident = [signature.ident.unraw().to_string()];
        let selector = [site.prefix, qualifier, &ident].concat();
        let qualified = if let Some(ty) = self_type {
            qualify(site.module, ty).map(|path| [path.as_slice(), &ident].concat())
        } else if qualifier.is_empty() {
            Some([site.module, &ident].concat())
        } else {
            // Trait methods require dispatch resolution, so preserve explicit
            // ownership without guessing their target at a call site.
            None
        };
        if let Some(qualified) = qualified {
            self.definitions
                .entry(qualified)
                .or_default()
                .push(self.units.len());
        }
        let facts = references(signature, body, self_type, 0);
        let method = inherent.map(|inherent| Method {
            receiver_mode: if inherent.direct_receiver {
                signature.receiver().and_then(explicit_receiver)
            } else {
                None
            },
            visible_in: visible_scope(site.module, inherent.visibility),
        });
        self.units.push(Unit {
            file: site.file.into(),
            selector: selector.clone(),
            span: source_span(location),
            module: site.module.to_vec(),
            references: facts.references,
            result: facts.result,
            method,
        });
        Nested {
            graph: self,
            file: site.file,
            module: site.module,
            selector,
            module_depth: 0,
        }
        .visit_block(body);
    }

    fn include_references(&self, entry: usize, destination: &mut ResolvedOwnership) {
        let mut frontier = VecDeque::from([entry]);
        let mut owned = BTreeSet::new();
        while let Some(index) = frontier.pop_front() {
            if !owned.insert(index) {
                continue;
            }
            let unit = &self.units[index];
            destination.include(unit.file.clone(), unit.span.clone());
            for reference in &unit.references {
                let target = match reference {
                    Reference::Path(path) => self.resolve(&unit.module, path, &mut BTreeSet::new()),
                    Reference::Method { receiver, name } => {
                        self.resolve_method(&unit.module, receiver, name)
                    }
                };
                if let Some(target) = target {
                    frontier.push_back(target);
                }
            }
        }
    }

    fn index_typed_methods(&mut self) {
        // All files and aliases are known here. An inherent impl declared on
        // a local type alias still belongs to the underlying nominal type.
        for (path, definitions) in &self.definitions {
            let inherent: Vec<_> = definitions
                .iter()
                .copied()
                .filter(|target| self.units[*target].method.is_some())
                .collect();
            if inherent.is_empty() {
                continue;
            }
            let Some((name, owner)) = path.split_last() else {
                continue;
            };
            let Some(mut owner) = self
                .lookup_type(owner.to_vec(), ReceiverMode::Value, &mut BTreeSet::new())
                .filter(|owner| owner.mode == ReceiverMode::Value)
            else {
                continue;
            };
            owner.path.push(name.to_owned());
            self.typed_methods
                .entry(owner.path)
                .or_default()
                .extend(inherent);
        }
    }

    fn resolve_method(&self, module: &[String], fact: &TypeFact, name: &str) -> Option<usize> {
        let receiver = self.resolve_type(module, fact, &mut BTreeSet::new())?;
        let mut path = receiver.path;
        path.push(name.to_owned());
        // Do not guess autoderef or autoref. At the receiver type itself a
        // matching inherent method takes precedence over trait candidates.
        let [method] = self.typed_methods.get(&path)?.as_slice() else {
            return None;
        };
        let declaration = self.units[*method].method.as_ref()?;
        (declaration.receiver_mode == Some(receiver.mode) && declaration.visible_from(module))
            .then_some(*method)
    }

    fn resolve_type(
        &self,
        module: &[String],
        fact: &TypeFact,
        seen: &mut BTreeSet<Name>,
    ) -> Option<ResolvedType> {
        match fact {
            TypeFact::Nominal { path, mode } => {
                self.lookup_type(qualify(module, path)?, *mode, seen)
            }
            TypeFact::Borrow { value, mode } => {
                let mut base = self.resolve_type(module, value, seen)?;
                if base.mode != ReceiverMode::Value {
                    return None;
                }
                base.mode = *mode;
                Some(base)
            }
            TypeFact::Field { owner, field } => {
                let base = self.resolve_type(module, owner, seen)?;
                let [TypeDeclaration::Concrete(fields)] = self.types.get(&base.path)?.as_slice()
                else {
                    return None;
                };
                let field = fields.get(field)?;
                if !module.starts_with(&field.visible_in) {
                    return None;
                }
                self.resolve_type(&base.path[..base.path.len() - 1], &field.fact, seen)
            }
            TypeFact::Returned(path) => {
                let declaration = self.resolve(module, path, &mut BTreeSet::new())?;
                let function = &self.units[declaration];
                if function
                    .method
                    .as_ref()
                    .is_some_and(|method| !method.visible_from(module))
                {
                    return None;
                }
                self.resolve_type(&function.module, function.result.as_ref()?, seen)
            }
        }
    }

    fn lookup_type(
        &self,
        path: Name,
        mode: ReceiverMode,
        seen: &mut BTreeSet<Name>,
    ) -> Option<ResolvedType> {
        // Only aliases recurse through declarations. Returning to the same
        // nominal type through a field is ordinary (e.g. a linked node).
        if !seen.insert(path.clone()) {
            return None;
        }
        let result = match self.types.get(&path).map(Vec::as_slice) {
            Some([TypeDeclaration::Concrete(_)]) => Some(ResolvedType {
                path: path.clone(),
                mode,
            }),
            Some([TypeDeclaration::Alias(target)]) => self
                .resolve_type(&path[..path.len() - 1], target, seen)
                .and_then(|mut target| {
                    if mode != ReceiverMode::Value {
                        if target.mode != ReceiverMode::Value {
                            return None;
                        }
                        target.mode = mode;
                    }
                    Some(target)
                }),
            Some(_) => None,
            None => self
                .redirect(&path)
                .and_then(|next| self.lookup_type(next, mode, seen)),
        };
        seen.remove(&path);
        result
    }

    fn resolve(
        &self,
        module: &[String],
        path: &[String],
        seen: &mut BTreeSet<Name>,
    ) -> Option<usize> {
        let name = qualify(module, path)?;
        self.lookup(name, seen)
    }

    fn lookup(&self, name: Name, seen: &mut BTreeSet<Name>) -> Option<usize> {
        if !seen.insert(name.clone()) {
            return None;
        }
        if let Some(declarations) = self.definitions.get(&name) {
            return match declarations.as_slice() {
                [target] => Some(*target),
                _ => None,
            };
        }
        self.lookup(self.redirect(&name)?, seen)
    }

    fn redirect(&self, name: &[String]) -> Option<Name> {
        // A qualified path can cross a re-export before its final component.
        for split in (0..name.len()).rev() {
            let Some(aliases) = self.modules.get(&name[..split]).and_then(|definitions| {
                match definitions.as_slice() {
                    [aliases] => Some(aliases),
                    _ => None,
                }
            }) else {
                continue;
            };
            let Some(target) = aliases.unique(&name[split]) else {
                continue;
            };
            return qualify(&name[..split], &[target, &name[split + 1..]].concat());
        }
        None
    }
}

struct Nested<'a> {
    graph: &'a mut Crate,
    file: &'a str,
    module: &'a [String],
    selector: Name,
    module_depth: usize,
}

impl<'ast> Visit<'ast> for Nested<'_> {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        self.selector.push(item.ident.unraw().to_string());
        self.module_depth += 1;
        visit::visit_item_mod(self, item);
        self.module_depth -= 1;
        self.selector.pop();
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.selector.push(item.sig.ident.unraw().to_string());
        let facts = references(&item.sig, &item.block, None, self.module_depth);
        self.graph.units.push(Unit {
            file: self.file.into(),
            selector: self.selector.clone(),
            span: source_span(item.span()),
            module: self.module.to_vec(),
            references: facts.references,
            result: facts.result,
            method: None,
        });
        visit::visit_item_fn(self, item);
        self.selector.pop();
    }
}

fn visible_scope(module: &[String], visibility: &syn::Visibility) -> Option<Name> {
    match visibility {
        syn::Visibility::Public(_) => Some(vec![]),
        syn::Visibility::Inherited => Some(module.to_vec()),
        syn::Visibility::Restricted(restricted) => {
            let path: Name = restricted
                .path
                .segments
                .iter()
                .map(|part| part.ident.unraw().to_string())
                .collect();
            if restricted.path.leading_colon.is_some()
                || path
                    .first()
                    .is_none_or(|name| !matches!(name.as_str(), "crate" | "self" | "super"))
            {
                return None;
            }
            qualify(module, &path)
        }
    }
}

fn source_span(span: proc_macro2::Span) -> Span {
    let position = |point: proc_macro2::LineColumn| Position {
        line: point.line,
        column: point.column + 1,
    };
    Span {
        start: position(span.start()),
        end: position(span.end()),
    }
}

fn qualify(module: &[String], path: &[String]) -> Option<Name> {
    let mut tail = path;
    let mut root = module;
    match tail.first()?.as_str() {
        "::" => return None,
        "crate" => {
            root = &[];
            tail = &tail[1..];
        }
        "self" => {
            tail = &tail[1..];
        }
        "super" => {
            while tail.first().is_some_and(|part| part == "super") {
                root = root.split_last()?.1;
                tail = &tail[1..];
            }
        }
        _ => {}
    }
    Some([root, tail].concat())
}
