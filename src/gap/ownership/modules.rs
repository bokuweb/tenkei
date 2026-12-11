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
    references::{Aliases, Reference, imports, references},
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
            crates.insert(target.src_path.clone(), graph);
        }

        let is_connected = crates.values().any(|graph| graph.files.contains(file));
        if !is_connected {
            let mut graph = Crate::default();
            let owner = resolved.source(&root, file)?;
            let ast = syn::parse_file(&owner.contents)
                .map_err(|error| format!("parse owned Rust source {file}: {error}"))?;
            graph.record(file, &[], &[], &ast.items);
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
            let explicit_path = module_path(module);
            if let Some((_, items)) = &module.content {
                let nested = explicit_path
                    .as_deref()
                    .map_or_else(|| directory.join(&member), |path| path_directory.join(path));
                self.children(&child, &nested, &nested, items)?;
            } else {
                let (path, next_directory) = match explicit_path {
                    Some(path) => {
                        let path = path_directory.join(path);
                        let Some(parent) = path.parent() else {
                            continue;
                        };
                        (path.clone(), parent.to_owned())
                    }
                    None => {
                        let flat = directory.join(format!("{member}.rs"));
                        let nested = directory.join(&member);
                        let index = nested.join("mod.rs");
                        match (flat.is_file(), index.is_file()) {
                            (true, false) => (flat, nested),
                            (false, true) => (index, nested),
                            _ => continue,
                        }
                    }
                };
                if let Some(relative) = package_file(self.root, self.package, self.packages, &path)
                {
                    self.load(&relative, &child, next_directory)?;
                }
            }
        }
        Ok(())
    }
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
}

#[derive(Default)]
struct Crate {
    files: BTreeSet<String>,
    modules: BTreeMap<Name, Vec<Aliases>>,
    definitions: BTreeMap<Name, Vec<usize>>,
    units: Vec<Unit>,
}

struct Site<'a> {
    file: &'a str,
    module: &'a [String],
    prefix: &'a [String],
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
                        let self_type = block.trait_.is_none().then_some(resolved_type.as_slice());
                        self.add(
                            &site,
                            &method.sig,
                            method.span(),
                            &method.block,
                            &ty,
                            self_type,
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

    fn add(
        &mut self,
        site: &Site<'_>,
        signature: &syn::Signature,
        location: proc_macro2::Span,
        body: &syn::Block,
        qualifier: &[String],
        self_type: Option<&[String]>,
    ) {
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
        self.units.push(Unit {
            file: site.file.into(),
            selector: selector.clone(),
            span: source_span(location),
            module: site.module.to_vec(),
            references: references(signature, body, self_type, 0),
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
                if let Some(target) =
                    self.resolve(&unit.module, &reference.path, &mut BTreeSet::new())
                {
                    frontier.push_back(target);
                }
            }
        }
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
            return self.resolve(&name[..split], &[target, &name[split + 1..]].concat(), seen);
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
        self.graph.units.push(Unit {
            file: self.file.into(),
            selector: self.selector.clone(),
            span: source_span(item.span()),
            module: self.module.to_vec(),
            references: references(&item.sig, &item.block, None, self.module_depth),
        });
        visit::visit_item_fn(self, item);
        self.selector.pop();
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
