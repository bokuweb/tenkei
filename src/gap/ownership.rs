use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
mod active_syntax;
mod modules;
mod references;
pub(super) use references::Aliases;

use super::{Mutant, Resolution, Span};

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

    pub(super) fn resolve(
        &self,
        resolution: &Resolution<'_>,
    ) -> Result<ResolvedOwnership, Failure> {
        self.resolve_with_cfg(resolution, false)
    }

    pub(super) fn resolve_with_cfg(
        &self,
        resolution: &Resolution<'_>,
        whole_file_cfg: bool,
    ) -> Result<ResolvedOwnership, Failure> {
        let mut resolved = ResolvedOwnership {
            files: self
                .0
                .iter()
                .filter(|(_, scope)| scope.whole_file)
                .map(|(file, _)| (file.clone(), Scope::Whole))
                .collect(),
            sources: BTreeMap::new(),
        };
        if self.is_scoped() || whole_file_cfg {
            modules::resolve(self, &mut resolved, resolution, whole_file_cfg)?;
        }
        Ok(resolved)
    }
}

fn is_source_path(path: &str) -> bool {
    path.ends_with(".rs")
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[derive(Clone)]
struct SourceSnapshot {
    location: PathBuf,
    canonical: PathBuf,
    contents: String,
}

impl SourceSnapshot {
    fn read(root: &Path, file: impl AsRef<Path>) -> Result<Self, Failure> {
        let file = file.as_ref();
        let location = root.join(file);
        let name = file.display();
        let canonical = location
            .canonicalize()
            .map_err(|error| format!("locate owned Rust source {name}: {error}"))?;
        if !canonical.starts_with(root) {
            return Err(format!("owned Rust source {name} is outside the Cargo workspace").into());
        }
        let contents = fs::read_to_string(&canonical)
            .map_err(|error| format!("read owned Rust source {name}: {error}"))?;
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

#[derive(Serialize)]
pub(super) enum Scope {
    Whole,
    Spans(BTreeSet<OwnedSpan>),
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct OwnedSpan {
    bounds: Span,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    inactive: BTreeSet<Span>,
}

fn contains(outer: &Span, inner: &Span) -> bool {
    outer.start <= inner.start && inner.start < inner.end && inner.end <= outer.end
}

pub(super) struct ResolvedOwnership {
    files: BTreeMap<String, Scope>,
    sources: BTreeMap<String, SourceSnapshot>,
}

impl ResolvedOwnership {
    pub(super) fn files(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub(super) fn contains_file(&self, file: &str) -> bool {
        self.files.contains_key(file)
    }

    pub(super) fn selection(&self) -> &BTreeMap<String, Scope> {
        &self.files
    }

    fn include<'a>(
        &mut self,
        file: String,
        bounds: Span,
        inactive: impl Iterator<Item = &'a Span>,
    ) {
        if let Scope::Spans(spans) = self
            .files
            .entry(file)
            .or_insert_with(|| Scope::Spans(BTreeSet::new()))
        {
            let inactive = inactive
                .filter(|span| contains(&bounds, span))
                .cloned()
                .collect();
            spans.insert(OwnedSpan { bounds, inactive });
        }
    }

    pub(super) fn owns(&self, mutant: &Mutant) -> bool {
        self.owns_span(&mutant.file, &mutant.span)
    }

    pub(super) fn owns_span(&self, file: &str, span: &Span) -> bool {
        match self.files.get(file) {
            Some(Scope::Whole) => true,
            Some(Scope::Spans(spans)) => spans.iter().any(|owned| {
                contains(&owned.bounds, span)
                    && !owned
                        .inactive
                        .iter()
                        .any(|inactive| contains(inactive, span))
            }),
            None => false,
        }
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

struct PackageInputs {
    manifest: PathBuf,
    build_script: Option<PathBuf>,
    tests: BTreeMap<Option<String>, TestSource>,
}

struct TestSource {
    path: PathBuf,
    requires_features: bool,
}

pub(super) use modules::{ModuleChild, module_child};

pub(super) struct TestTarget {
    pub package: String,
    pub target: Option<String>,
    pub source: PathBuf,
    pub requires_features: bool,
}

/// Retain one coherent snapshot for every law scope and selected test harness.
pub(super) struct WorkspaceInputs {
    root: PathBuf,
    packages: BTreeMap<String, PackageInputs>,
    inputs: BTreeMap<PathBuf, SourceSnapshot>,
}

impl WorkspaceInputs {
    pub(super) fn load(directory: Option<&Path>) -> Result<Self, Failure> {
        let mut workspace = modules::workspace_inputs(directory)?;
        workspace.watch(Path::new("Cargo.toml"))?;
        for optional in ["Cargo.lock", ".cargo/config", ".cargo/config.toml"] {
            let path = Path::new(optional);
            if workspace.root.join(path).is_file() {
                workspace.watch(path)?;
            }
        }
        Ok(workspace)
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn has_package(&self, package: &str) -> bool {
        self.packages.contains_key(package)
    }

    pub(super) fn test_targets(&self) -> Vec<TestTarget> {
        self.packages
            .iter()
            .flat_map(|(package, inputs)| {
                inputs.tests.iter().map(move |(target, source)| TestTarget {
                    package: package.clone(),
                    target: target.clone(),
                    source: source.path.clone(),
                    requires_features: source.requires_features,
                })
            })
            .collect()
    }

    pub(super) fn test_source_id(&self, canonical: &Path) -> Result<String, Failure> {
        let relative = canonical.strip_prefix(&self.root)?;
        let mut components = Vec::new();
        for component in relative.components() {
            components.push(component.as_os_str().to_str().ok_or_else(|| {
                format!(
                    "Rust test source path is not UTF-8: {}",
                    canonical.display()
                )
            })?);
        }
        Ok(components.join("/"))
    }

    pub(super) fn read_test_source(
        &mut self,
        package: &str,
        file: &Path,
    ) -> Result<Option<(PathBuf, syn::File)>, Failure> {
        let source = SourceSnapshot::read(&self.root, file)?;
        let owner = self
            .packages
            .iter()
            .filter_map(|(name, package)| {
                let parent = package.manifest.parent()?;
                source
                    .canonical
                    .starts_with(parent)
                    .then_some((name, parent))
            })
            .max_by_key(|(_, parent)| parent.components().count());
        if owner.is_none_or(|(name, _)| name != package) {
            return Ok(None);
        }
        let canonical = source.canonical.clone();
        let parsed = syn::parse_file(&source.contents)
            .map_err(|error| format!("parse Rust test source {}: {error}", file.display()))?;
        self.insert(source)?;
        Ok(Some((canonical, parsed)))
    }

    pub(super) fn include_test(
        &mut self,
        package: &str,
        target: Option<&str>,
    ) -> Result<(), Failure> {
        if let Some(inputs) = self.packages.get(package) {
            let manifest = inputs.manifest.clone();
            let harness = inputs
                .tests
                .get(&target.map(str::to_owned))
                .map(|source| source.path.clone());
            let build_script = inputs.build_script.clone();
            self.watch(&manifest)?;
            if let Some(build_script) = build_script {
                self.watch(&build_script)?;
            }
            if let Some(harness) = harness {
                self.watch(&harness)?;
            }
        }
        Ok(())
    }

    pub(super) fn include_ownership(
        &mut self,
        ownership: &ResolvedOwnership,
    ) -> Result<(), Failure> {
        for snapshot in ownership.sources.values() {
            self.insert(snapshot.clone())?;
        }
        for file in ownership.files() {
            self.watch(Path::new(file))?;
        }
        Ok(())
    }

    fn watch(&mut self, file: &Path) -> Result<(), Failure> {
        if !self.inputs.contains_key(&self.root.join(file)) {
            self.insert(SourceSnapshot::read(&self.root, file)?)?;
        }
        Ok(())
    }

    fn insert(&mut self, source: SourceSnapshot) -> Result<(), Failure> {
        if let Some(previous) = self.inputs.get(&source.location) {
            if previous.canonical != source.canonical || previous.contents != source.contents {
                return Err(Self::changed(&source.location).into());
            }
        } else {
            self.inputs.insert(source.location.clone(), source);
        }
        Ok(())
    }

    pub(super) fn ensure_current(&self) -> Result<(), Failure> {
        for (path, input) in &self.inputs {
            if !input
                .matches_current()
                .map_err(|error| format!("{}: {error}", Self::changed(path)))?
            {
                return Err(Self::changed(path).into());
            }
        }
        Ok(())
    }

    fn changed(path: &Path) -> String {
        format!(
            "law test input {} changed during gap selection or execution",
            path.display()
        )
    }
}
