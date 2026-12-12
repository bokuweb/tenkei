use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    Baseline, CargoFeatures, Finding, Mutant, MutantStatus, Options, Position, Report,
    ResolvedOwnership, RunSelection, Status, cache::publish, create_output, discover, print_report,
    read_json, run_fresh, selection::Inventory,
};

type Failure = Box<dyn Error>;

const LEGACY_SELECTION_VERSION: u32 = 1;
const SELECTION_VERSION: u32 = 2;

struct Source {
    canonical: PathBuf,
    text: String,
    lines: Vec<usize>,
    file_digest: String,
}

impl Source {
    fn read(workspace: &Path, file: &str) -> Result<Self, Failure> {
        let canonical = workspace
            .join(file)
            .canonicalize()
            .map_err(|error| format!("locate owned source {file}: {error}"))?;
        if !canonical.starts_with(workspace) {
            return Err(format!("owned source {file} is outside the Cargo workspace").into());
        }
        let text = fs::read_to_string(&canonical)
            .map_err(|error| format!("read owned source {file}: {error}"))?;
        let lines = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        let file_digest = format!("{:x}", Sha256::digest(text.as_bytes()));
        Ok(Self {
            canonical,
            text,
            lines,
            file_digest,
        })
    }

    fn offset(&self, position: &Position) -> Option<usize> {
        let line = position.line.checked_sub(1)?;
        let start = *self.lines.get(line)?;
        let end = self.lines.get(line + 1).copied().unwrap_or(self.text.len());
        let text = self.text[start..end].trim_end_matches(['\r', '\n']);
        let offset = text
            .char_indices()
            .map(|(index, _)| index)
            .chain(std::iter::once(text.len()))
            .nth(position.column.checked_sub(1)?)?;
        Some(start + offset)
    }

    fn digest(&self, mutant: &Mutant) -> Option<String> {
        let start = self.offset(&mutant.span.start)?;
        let end = self.offset(&mutant.span.end)?;
        let original = self.text.get(start..end)?;
        (!original.is_empty()).then(|| format!("{:x}", Sha256::digest(original.as_bytes())))
    }
}

pub(super) struct Sources {
    workspace: PathBuf,
    files: BTreeMap<String, Source>,
}

impl Sources {
    pub(super) fn capture(ownership: &ResolvedOwnership) -> Result<Self, Failure> {
        let project = Command::new("cargo")
            .args(["locate-project", "--workspace", "--message-format", "plain"])
            .output()?;
        if !project.status.success() {
            return Err(format!(
                "locate Cargo workspace for gap replay: {}",
                String::from_utf8_lossy(&project.stderr).trim()
            )
            .into());
        }
        let manifest = String::from_utf8(project.stdout)?;
        let manifest = Path::new(manifest.trim_end_matches(['\r', '\n']));
        let workspace = manifest
            .parent()
            .ok_or("Cargo workspace manifest has no parent")?
            .canonicalize()?;
        let files = ownership
            .files()
            .map(|file| Ok((file.to_owned(), Source::read(&workspace, file)?)))
            .collect::<Result<_, Failure>>()?;
        Ok(Self { workspace, files })
    }

    fn ensure_current(&self) -> Result<(), Failure> {
        for (file, source) in &self.files {
            let location = self.workspace.join(file);
            if location.canonicalize()? != source.canonical
                || fs::read_to_string(location)? != source.text
            {
                return Err(format!("owned source {file} changed during gap replay").into());
            }
        }
        Ok(())
    }

    fn digest(&self, mutant: &Mutant) -> Result<String, Failure> {
        self.files
            .get(&mutant.file)
            .and_then(|source| source.digest(mutant))
            .ok_or_else(|| {
                format!("cannot read original source for mutant {:?}", mutant.name).into()
            })
    }

    fn file_digest(&self, mutant: &Mutant) -> Result<&str, Failure> {
        self.files
            .get(&mutant.file)
            .map(|source| source.file_digest.as_str())
            .ok_or_else(|| format!("cannot locate source for mutant {:?}", mutant.name).into())
    }

    pub(super) fn candidate_key(&self, mutant: &Mutant) -> Result<String, Failure> {
        anchor_key(mutant, &self.digest(mutant)?)
    }

    fn anchors<'a>(
        &self,
        mutants: impl IntoIterator<Item = &'a Mutant>,
    ) -> Result<BTreeMap<String, Vec<&'a Mutant>>, Failure> {
        let mut anchors = BTreeMap::<_, Vec<_>>::new();
        for mutant in mutants {
            let key = self.candidate_key(mutant)?;
            anchors.entry(key).or_default().push(mutant);
        }
        Ok(anchors)
    }
}

fn anchor_key(mutant: &Mutant, source_digest: &str) -> Result<String, Failure> {
    // cargo-mutants prefixes its description with the source location. The
    // remaining description includes the qualified function name when present.
    let location = format!(
        "{}:{}:{}: ",
        mutant.file, mutant.span.start.line, mutant.span.start.column,
    );
    let description = mutant
        .name
        .strip_prefix(&location)
        .ok_or_else(|| format!("invalid location prefix on mutant {:?}", mutant.name))?;
    let identity = serde_json::to_vec(&(
        &mutant.package,
        &mutant.file,
        &mutant.genre,
        &mutant.replacement,
        description,
        source_digest,
    ))?;
    Ok(format!("rust-v1:{:x}", Sha256::digest(identity)))
}

#[derive(Deserialize, Serialize)]
pub(super) struct Selection {
    version: u32,
    workspace: PathBuf,
    law: Option<String>,
    require_reproducible: bool,
    #[serde(default)]
    features: CargoFeatures,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package: Option<String>,
    gaps: Vec<SavedGap>,
}

#[derive(Deserialize, Serialize)]
struct SavedGap {
    mutant: Mutant,
    source_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<SavedAnchor>,
}

#[derive(Deserialize, Serialize)]
struct SavedAnchor {
    key: String,
    unique: bool,
    file_digest: String,
}

#[derive(Deserialize)]
struct Previous {
    status: Status,
    law: Option<String>,
    baseline: Option<Baseline>,
    runner_status: Option<Status>,
    planned_mutants: usize,
    findings: Vec<Finding>,
    rerun_selection: Option<Selection>,
}

fn validate_completion(
    status: Status,
    baseline: Option<&Baseline>,
    planned: usize,
    findings: &[Finding],
) -> Result<(), Failure> {
    let complete = match status {
        Status::NoMutants => planned == 0 && baseline.is_none(),
        Status::Passed | Status::Gaps | Status::Timeout | Status::NoViableMutants => {
            planned > 0 && baseline == Some(&Baseline::Passed)
        }
        Status::BaselineFailed => false,
    };
    let candidates: BTreeSet<_> = findings.iter().map(|finding| &finding.mutant).collect();
    if !complete || findings.len() != planned || candidates.len() != planned {
        return Err(
            "--gaps-of requires a completed whole-run gap report with all candidate outcomes"
                .into(),
        );
    }
    Ok(())
}

fn gaps<'a>(findings: &'a [Finding], options: &'a Options) -> impl Iterator<Item = &'a Mutant> {
    findings
        .iter()
        .filter(|finding| match finding.status {
            MutantStatus::Survived | MutantStatus::Timeout => true,
            MutantStatus::Caught if options.require_reproducible => {
                let law = options.law.as_deref().expect("strict policy selects a law");
                !finding
                    .routed_evidence
                    .iter()
                    .any(|entry| entry.supports_reproducible_detection(law))
            }
            _ => false,
        })
        .map(|finding| &finding.mutant)
}

impl Selection {
    fn from_report(
        report: &Report,
        options: &Options,
        sources: &Sources,
        inventory: Option<&BTreeSet<Mutant>>,
    ) -> Result<Self, Failure> {
        validate_completion(
            report.status,
            report.baseline.as_ref(),
            report.planned_mutants,
            &report.findings,
        )?;
        sources.ensure_current()?;
        let anchors = match inventory {
            Some(candidates) => sources.anchors(candidates)?,
            None => sources.anchors(report.findings.iter().map(|finding| &finding.mutant))?,
        };
        let gaps = gaps(&report.findings, options)
            .map(|mutant| {
                let source_digest = sources.digest(mutant)?;
                let key = anchor_key(mutant, &source_digest)?;
                let unique = anchors
                    .get(&key)
                    .is_some_and(|candidates| candidates.len() == 1);
                Ok(SavedGap {
                    mutant: mutant.clone(),
                    source_digest,
                    anchor: Some(SavedAnchor {
                        key,
                        unique,
                        file_digest: sources.file_digest(mutant)?.to_owned(),
                    }),
                })
            })
            .collect::<Result<_, Failure>>()?;
        Ok(Self {
            version: SELECTION_VERSION,
            workspace: sources.workspace.clone(),
            law: options.law.clone(),
            require_reproducible: options.require_reproducible,
            features: options.features.clone(),
            package: options.package.clone(),
            gaps,
        })
    }

    fn read(path: &Path, options: &Options, sources: &Sources) -> Result<Self, Failure> {
        let previous: Previous = read_json(&path.join("report.json")).map_err(|error| {
            format!("--gaps-of requires a readable whole-run gap report: {error}")
        })?;
        validate_completion(
            previous.status,
            previous.baseline.as_ref(),
            previous.planned_mutants,
            &previous.findings,
        )?;
        let selection = previous
            .rerun_selection
            .ok_or("--gaps-of requires a completed whole-run gap report with rerun selection")?;
        if !matches!(
            selection.version,
            LEGACY_SELECTION_VERSION | SELECTION_VERSION
        ) {
            return Err("--gaps-of report has an unsupported selection version".into());
        }
        if selection.workspace != sources.workspace {
            return Err(format!(
                "--gaps-of report belongs to Cargo workspace {}, expected {}",
                selection.workspace.display(),
                sources.workspace.display()
            )
            .into());
        }
        if previous.law != options.law
            || selection.law != options.law
            || selection.require_reproducible != options.require_reproducible
            || previous.runner_status.is_some() != options.require_reproducible
        {
            return Err(
                "--gaps-of requires the same law and reproducibility policy as the prior report"
                    .into(),
            );
        }
        if selection.features != options.features {
            return Err(
                "--gaps-of requires the same Cargo feature flags as the prior report".into(),
            );
        }
        if selection.package != options.package {
            return Err("--gaps-of requires the same Cargo package as the prior report".into());
        }
        let expected: BTreeSet<_> = gaps(&previous.findings, options).collect();
        let selected: BTreeSet<_> = selection.gaps.iter().map(|gap| &gap.mutant).collect();
        if selection.gaps.len() != selected.len() || selected != expected {
            return Err("--gaps-of selection does not match the prior report's gaps".into());
        }
        if selection.version == SELECTION_VERSION {
            let mut anchors = BTreeMap::new();
            for gap in &selection.gaps {
                let key = anchor_key(&gap.mutant, &gap.source_digest)?;
                let anchor = gap
                    .anchor
                    .as_ref()
                    .filter(|anchor| anchor.key == key)
                    .ok_or("--gaps-of selection has an invalid stable candidate key")?;
                if let Some(was_unique) = anchors.insert(&anchor.key, anchor.unique)
                    && (was_unique || anchor.unique)
                {
                    return Err(
                        "--gaps-of selection claims a repeated candidate key is unique".into(),
                    );
                }
            }
        }
        Ok(selection)
    }

    fn current(
        self,
        candidates: &BTreeSet<Mutant>,
        sources: &Sources,
    ) -> Result<BTreeSet<Mutant>, Failure> {
        if self.version == LEGACY_SELECTION_VERSION {
            return self.current_legacy(candidates, sources);
        }
        let index = sources.anchors(candidates)?;
        let mut selected = BTreeSet::new();
        for gap in self.gaps {
            let anchor = gap
                .anchor
                .expect("v2 keys were validated when reading the report");
            let matching = index.get(&anchor.key).ok_or_else(|| {
                format!(
                    "--gaps-of candidate {:?} changed its original source, is missing, or is outside current ownership",
                    gap.mutant.name,
                )
            })?;
            let candidate = match matching.as_slice() {
                [only] if anchor.unique => *only,
                _ if anchor.file_digest == sources.file_digest(&gap.mutant)? => matching
                    .iter()
                    .copied()
                    .find(|candidate| *candidate == &gap.mutant)
                    .ok_or_else(|| ambiguous(&gap.mutant))?,
                _ => return Err(ambiguous(&gap.mutant)),
            };
            if !selected.insert(candidate.clone()) {
                return Err(ambiguous(&gap.mutant));
            }
        }
        Ok(selected)
    }

    fn current_legacy(
        self,
        candidates: &BTreeSet<Mutant>,
        sources: &Sources,
    ) -> Result<BTreeSet<Mutant>, Failure> {
        let mut selected = BTreeSet::new();
        for gap in self.gaps {
            if !candidates.contains(&gap.mutant) {
                return Err(format!(
                    "--gaps-of candidate {:?} is missing, changed, or outside current ownership",
                    gap.mutant.name
                )
                .into());
            }
            if sources.digest(&gap.mutant)? != gap.source_digest {
                return Err(format!(
                    "--gaps-of candidate {:?} changed its original source",
                    gap.mutant.name
                )
                .into());
            }
            selected.insert(gap.mutant);
        }
        Ok(selected)
    }
}

fn ambiguous(mutant: &Mutant) -> Failure {
    format!(
        "--gaps-of candidate {:?} has an ambiguous stable key in changed source",
        mutant.name
    )
    .into()
}

pub(super) fn run(
    options: &Options,
    ownership: &ResolvedOwnership,
    sources: &Sources,
) -> Result<i32, Failure> {
    let previous =
        if let Some(path) = &options.gaps_of {
            Some(path.canonicalize().map_err(|error| {
                format!("locate --gaps-of directory {}: {error}", path.display())
            })?)
        } else {
            None
        };
    let prior = previous
        .as_ref()
        .map(|path| Selection::read(path, options, sources))
        .transpose()?;
    let diff = options
        .selection
        .diff_base
        .as_deref()
        .map(|base| super::diff::DiffScope::load(&sources.workspace, base, ownership.files()))
        .transpose()?;
    let candidates = discover(options, ownership)?.owned;
    let inventory = Inventory::new(&candidates, sources)?;
    let prior = prior
        .map(|selection| selection.current(&candidates, sources))
        .transpose()?;
    let mut selected = inventory.select(&options.selection, prior)?;
    if let Some(diff) = &diff {
        selected.retain(|candidate| diff.includes(candidate));
    }
    sources.ensure_current()?;
    let output = create_output(&options.output)?;
    let mut report = run_fresh(
        options,
        ownership,
        &output,
        Some(RunSelection {
            mutants: &selected,
            filter: true,
        }),
    )?;
    ownership.ensure_current()?;
    sources.ensure_current()?;
    report.rerun_of = previous;
    let mut selection = inventory.report(Some(&selected), &options.selection);
    selection.diff_base = diff.as_ref().map(|diff| diff.commit().to_owned());
    report.candidate_inventory = Some(selection);
    finish_with_inventory(options, &output, report, Some(sources), Some(&candidates))
}

pub(super) fn finish(
    options: &Options,
    output: &Path,
    report: Report,
    sources: Option<&Sources>,
) -> Result<i32, Failure> {
    finish_with_inventory(options, output, report, sources, None)
}

fn finish_with_inventory(
    options: &Options,
    output: &Path,
    mut report: Report,
    sources: Option<&Sources>,
    inventory: Option<&BTreeSet<Mutant>>,
) -> Result<i32, Failure> {
    report.apply_route_policy(options);
    report.rerun_selection = sources
        .and_then(|sources| Selection::from_report(&report, options, sources, inventory).ok());
    if report.candidate_inventory.is_none()
        && report.rerun_selection.is_some()
        && let Some(sources) = sources
        && let Ok(inventory) = Inventory::new(
            report.findings.iter().map(|finding| &finding.mutant),
            sources,
        )
    {
        report.candidate_inventory = Some(inventory.report(None, &options.selection));
    }
    publish(&output.join("report.json"), &report)?;
    print_report(report)
}
