use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
};

use serde::Serialize;
mod modules;
mod references;

use super::{Mutant, Span};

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

    pub(super) fn resolve(&self) -> Result<ResolvedOwnership, Failure> {
        let mut resolved = ResolvedOwnership {
            files: self
                .0
                .iter()
                .filter(|(_, scope)| scope.whole_file)
                .map(|(file, _)| (file.clone(), Scope::Whole))
                .collect(),
            sources: BTreeMap::new(),
        };
        if self.is_scoped() {
            modules::resolve(self, &mut resolved)?;
        }
        Ok(resolved)
    }
}

fn is_source_path(path: &str) -> bool {
    path.ends_with(".rs")
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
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

#[derive(Serialize)]
pub(super) enum Scope {
    Whole,
    Spans(BTreeSet<Span>),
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

    fn include(&mut self, file: String, span: Span) {
        if let Scope::Spans(spans) = self
            .files
            .entry(file)
            .or_insert_with(|| Scope::Spans(BTreeSet::new()))
        {
            spans.insert(span);
        }
    }

    pub(super) fn owns(&self, mutant: &Mutant) -> bool {
        match self.files.get(&mutant.file) {
            Some(Scope::Whole) => true,
            Some(Scope::Spans(spans)) => spans.iter().any(|span| {
                span.start <= mutant.span.start
                    && mutant.span.start < mutant.span.end
                    && mutant.span.end <= span.end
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
