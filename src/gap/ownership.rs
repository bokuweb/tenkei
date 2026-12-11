use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::Serialize;
use syn::{
    ext::IdentExt,
    spanned::Spanned,
    visit::{self, Visit},
};

use super::{Mutant, Position, Span};

type Failure = Box<dyn Error>;

#[derive(Default, Serialize)]
pub(super) struct Ownership(BTreeMap<String, FileOwnership>);

#[derive(Default, Serialize)]
struct FileOwnership {
    whole_file: bool,
    symbols: BTreeSet<String>,
}

impl Ownership {
    pub(super) fn insert_file(&mut self, file: &str) -> Result<(), Failure> {
        self.file_scope(file)?.whole_file = true;
        Ok(())
    }

    pub(super) fn insert_selector(&mut self, selector: &str) -> Result<(), Failure> {
        let Some((file, symbol)) = selector.split_once('#') else {
            return self.insert_file(selector);
        };
        self.file_scope(file)?
            .symbols
            .insert(symbol.replace('.', "::"));
        Ok(())
    }

    fn file_scope(&mut self, file: &str) -> Result<&mut FileOwnership, Failure> {
        if !is_source_path(file) {
            return Err(format!("expected an exact workspace-relative Rust path: {file}").into());
        }
        Ok(self.0.entry(file.to_owned()).or_default())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn is_scoped(&self) -> bool {
        self.0.values().any(|scope| !scope.symbols.is_empty())
    }

    pub(super) fn files(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub(super) fn contains_file(&self, file: &str) -> bool {
        self.0.contains_key(file)
    }

    pub(super) fn resolve(&self) -> Result<ResolvedOwnership, Failure> {
        let mut resolved = ResolvedOwnership::default();
        if !self.is_scoped() {
            return Ok(resolved);
        }
        let root = workspace_root()?;
        for (file, scope) in &self.0 {
            if scope.symbols.is_empty() {
                continue;
            }
            let source = SourceSnapshot::read(&root, file)?;
            let parsed = syn::parse_file(&source.contents)
                .map_err(|error| format!("parse owned Rust source {file}: {error}"))?;
            let mut functions = Functions::default();
            functions.visit_file(&parsed);
            let mut owned = Vec::new();
            for symbol in &scope.symbols {
                match functions.spans.get(symbol).map(Vec::as_slice) {
                    Some([span]) => owned.push(span.clone()),
                    Some(_) => {
                        return Err(format!("ambiguous owned Rust function {file}#{symbol}").into());
                    }
                    None => {
                        return Err(
                            format!("owned Rust function {file}#{symbol} was not found").into()
                        );
                    }
                }
            }
            if !scope.whole_file {
                resolved.spans.insert(file.clone(), owned);
            }
            resolved.sources.insert(file.clone(), source);
        }
        Ok(resolved)
    }
}

fn is_source_path(path: &str) -> bool {
    path.ends_with(".rs")
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn workspace_root() -> Result<PathBuf, Failure> {
    let output = Command::new("cargo")
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(format!("locate Cargo workspace: {}", output.status).into());
    }
    let manifest = std::str::from_utf8(&output.stdout)?.trim_end_matches(['\r', '\n']);
    let manifest = Path::new(manifest);
    if !manifest.is_absolute() || manifest.file_name().is_none_or(|name| name != "Cargo.toml") {
        return Err("Cargo workspace lookup did not return an absolute manifest path".into());
    }
    Ok(manifest
        .parent()
        .ok_or("Cargo manifest has no parent")?
        .canonicalize()?)
}

struct SourceSnapshot {
    location: PathBuf,
    canonical: PathBuf,
    contents: String,
}

impl SourceSnapshot {
    fn read(root: &Path, file: &str) -> Result<Self, Failure> {
        let location = root.join(file);
        let canonical = location
            .canonicalize()
            .map_err(|error| format!("locate owned Rust source {file}: {error}"))?;
        if !canonical.starts_with(root) {
            return Err(format!("owned Rust source {file} is outside the Cargo workspace").into());
        }
        let contents = fs::read_to_string(&canonical)
            .map_err(|error| format!("read owned Rust source {file}: {error}"))?;
        Ok(Self {
            location,
            canonical,
            contents,
        })
    }

    fn matches_current(&self) -> std::io::Result<bool> {
        Ok(self.location.canonicalize()? == self.canonical
            && fs::read_to_string(&self.canonical)? == self.contents)
    }
}

#[derive(Default)]
pub(super) struct ResolvedOwnership {
    spans: BTreeMap<String, Vec<Span>>,
    sources: BTreeMap<String, SourceSnapshot>,
}

impl ResolvedOwnership {
    pub(super) fn owns(&self, mutant: &Mutant) -> bool {
        self.spans.get(&mutant.file).is_none_or(|spans| {
            spans.iter().any(|span| {
                span.start <= mutant.span.start
                    && mutant.span.start < span.end
                    && mutant.span.end <= span.end
            })
        })
    }

    pub(super) fn ensure_current(&self) -> Result<(), Failure> {
        for (file, snapshot) in &self.sources {
            if !snapshot.matches_current()? {
                return Err(format!(
                    "owned Rust source {file} changed during gap selection or execution"
                )
                .into());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Functions {
    namespace: Vec<String>,
    spans: BTreeMap<String, Vec<Span>>,
}

impl Functions {
    fn within(&mut self, name: String, visit: impl FnOnce(&mut Self)) {
        self.namespace.push(name);
        visit(self);
        self.namespace.pop();
    }

    fn record(&mut self, span: proc_macro2::Span) {
        let position = |point: proc_macro2::LineColumn| Position {
            line: point.line,
            column: point.column + 1,
        };
        self.spans
            .entry(self.namespace.join("::"))
            .or_default()
            .push(Span {
                start: position(span.start()),
                end: position(span.end()),
            });
    }

    fn within_function(
        &mut self,
        ident: &syn::Ident,
        span: proc_macro2::Span,
        visit: impl FnOnce(&mut Self),
    ) {
        self.within(ident.unraw().to_string(), |this| {
            this.record(span);
            visit(this);
        });
    }
}

impl<'ast> Visit<'ast> for Functions {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        self.within(node.ident.unraw().to_string(), |this| {
            visit::visit_item_mod(this, node)
        });
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.within_function(&node.sig.ident, node.span(), |this| {
            visit::visit_item_fn(this, node)
        });
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let syn::Type::Path(self_type) = node.self_ty.as_ref() else {
            return;
        };
        if self_type.qself.is_some() {
            return;
        }
        let name = self_type
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.unraw().to_string())
            .collect::<Vec<_>>()
            .join("::");
        self.within(name, |this| visit::visit_item_impl(this, node));
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.within_function(&node.sig.ident, node.span(), |this| {
            visit::visit_impl_item_fn(this, node)
        });
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        self.within(node.ident.unraw().to_string(), |this| {
            visit::visit_item_trait(this, node)
        });
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if node.default.is_some() {
            self.within_function(&node.sig.ident, node.span(), |this| {
                visit::visit_trait_item_fn(this, node)
            });
        }
    }
}
