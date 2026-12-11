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
    Baseline, Finding, Mutant, MutantStatus, Options, Position, Report, ResolvedOwnership,
    RunSelection, Status, cache::publish, create_output, discover, print_report, read_json,
    run_fresh,
};

type Failure = Box<dyn Error>;

const SELECTION_VERSION: u32 = 1;

struct Source {
    canonical: PathBuf,
    text: String,
    lines: Vec<usize>,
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
        Ok(Self {
            canonical,
            text,
            lines,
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
}

#[derive(Deserialize, Serialize)]
pub(super) struct Selection {
    version: u32,
    workspace: PathBuf,
    law: Option<String>,
    require_reproducible: bool,
    gaps: Vec<SavedGap>,
}

#[derive(Deserialize, Serialize)]
struct SavedGap {
    mutant: Mutant,
    source_digest: String,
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
    fn from_report(report: &Report, options: &Options, sources: &Sources) -> Result<Self, Failure> {
        validate_completion(
            report.status,
            report.baseline.as_ref(),
            report.planned_mutants,
            &report.findings,
        )?;
        sources.ensure_current()?;
        let gaps = gaps(&report.findings, options)
            .map(|mutant| {
                Ok(SavedGap {
                    mutant: mutant.clone(),
                    source_digest: sources.digest(mutant)?,
                })
            })
            .collect::<Result<_, Failure>>()?;
        Ok(Self {
            version: SELECTION_VERSION,
            workspace: sources.workspace.clone(),
            law: options.law.clone(),
            require_reproducible: options.require_reproducible,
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
        if selection.version != SELECTION_VERSION {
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
        let expected: BTreeSet<_> = gaps(&previous.findings, options).collect();
        let selected: BTreeSet<_> = selection.gaps.iter().map(|gap| &gap.mutant).collect();
        if selection.gaps.len() != selected.len() || selected != expected {
            return Err("--gaps-of selection does not match the prior report's gaps".into());
        }
        Ok(selection)
    }

    fn current(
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

pub(super) fn run(
    options: &Options,
    ownership: &ResolvedOwnership,
    sources: &Sources,
    previous: &Path,
) -> Result<i32, Failure> {
    let previous = previous
        .canonicalize()
        .map_err(|error| format!("locate --gaps-of directory {}: {error}", previous.display()))?;
    let selection = Selection::read(&previous, options, sources)?;
    let selected = if selection.gaps.is_empty() {
        BTreeSet::new()
    } else {
        selection.current(&discover(options, ownership)?.owned, sources)?
    };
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
    report.rerun_of = Some(previous);
    finish(options, &output, report, Some(sources))
}

pub(super) fn finish(
    options: &Options,
    output: &Path,
    mut report: Report,
    sources: Option<&Sources>,
) -> Result<i32, Failure> {
    report.apply_route_policy(options);
    report.rerun_selection =
        sources.and_then(|sources| Selection::from_report(&report, options, sources).ok());
    publish(&output.join("report.json"), &report)?;
    print_report(report)
}
