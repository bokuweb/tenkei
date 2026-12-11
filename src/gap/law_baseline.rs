use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    io::BufRead,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use tenkei::registry::Registry;

use super::{
    Baseline, Finding, Mutant, MutantStatus, Options, Ownership, Report, ResolvedOwnership,
    RunSelection, cache::publish, discover, ownership::WorkspaceInputs, read_json, report_log,
    run_with_target,
};

type Failure = Box<dyn Error>;

pub(super) enum Inputs {
    Explicit {
        manifest: PathBuf,
        bindings: PathBuf,
    },
    Discovered {
        id: Option<String>,
        file: Option<String>,
        test: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bindings {
    bindings: Vec<Binding>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub law: String,
    pub package: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub test: String,
}

impl Binding {
    fn valid_names(&self) -> bool {
        let cargo_name = |name: &str| {
            name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        };
        cargo_name(&self.package)
            && self.target.as_deref().is_none_or(cargo_name)
            && self.test.split("::").all(|name| {
                let name = name.strip_prefix("r#").unwrap_or(name);
                name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                    && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
    }

    pub(super) fn arguments(&self, command: &mut Command) {
        let target = self.target.as_ref().map_or_else(
            || "--cargo-arg=--lib".to_owned(),
            |target| format!("--cargo-arg=--test={target}"),
        );
        command.args([
            target,
            "--cargo-arg=--locked".to_owned(),
            "--cargo-test-arg=--".to_owned(),
            "--cargo-test-arg=--exact".to_owned(),
            format!("--cargo-test-arg={}", self.test),
            "--cargo-test-arg=--color=never".to_owned(),
            "--cargo-test-arg=--format=pretty".to_owned(),
        ]);
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
struct LawIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    law: String,
}

pub(super) struct RegisteredLaw {
    pub file: Option<String>,
    pub binding: Binding,
    pub owns: Vec<String>,
}

struct Plan {
    identity: LawIdentity,
    binding: Binding,
    resolved: ResolvedOwnership,
    mutants: BTreeSet<Mutant>,
    filter: bool,
}

fn explicit_laws(manifest: &Path, bindings: &Path) -> Result<Vec<RegisteredLaw>, Failure> {
    let mut bindings: Bindings = read_json(bindings)?;
    let registry: Registry = read_json(manifest)?;
    bindings.bindings.sort_by(|a, b| a.law.cmp(&b.law));
    if bindings
        .bindings
        .windows(2)
        .any(|pair| pair[0].law == pair[1].law)
    {
        return Err("law test bindings must contain one test per law".into());
    }

    bindings
        .bindings
        .into_iter()
        .map(|binding| {
            let owns = registry.get(&binding.law)?.owns.clone();
            Ok(RegisteredLaw {
                file: None,
                binding,
                owns,
            })
        })
        .collect()
}

fn plans(
    options: &Options,
    inputs: &Inputs,
    workspace: &mut WorkspaceInputs,
) -> Result<Vec<Plan>, Failure> {
    let mut laws = match inputs {
        Inputs::Explicit { manifest, bindings } => explicit_laws(manifest, bindings)?,
        Inputs::Discovered { id, file, test } => {
            let mut laws = super::law_discovery::discover(
                workspace,
                &options.features,
                options.package.as_deref(),
            )?;
            laws.retain(|law| {
                id.as_ref().is_none_or(|id| &law.binding.law == id)
                    && file
                        .as_ref()
                        .is_none_or(|file| law.file.as_ref() == Some(file))
                    && test.as_ref().is_none_or(|test| &law.binding.test == test)
            });
            if laws.is_empty() {
                return Err("no discovered laws match --law, --law-file, and --test-name".into());
            }
            laws
        }
    };
    if let Some(package) = &options.package {
        laws.retain(|law| &law.binding.package == package);
    }
    // Keep the original law-first ordering, with the source path breaking ties.
    laws.sort_by(|a, b| (&a.binding.law, &a.file).cmp(&(&b.binding.law, &b.file)));
    if laws.is_empty() {
        return Err("law test bindings must select at least one law".into());
    }

    laws.into_iter()
        .map(|law| {
            let RegisteredLaw {
                file,
                binding,
                owns,
            } = law;
            let identity = LawIdentity {
                file,
                law: binding.law.clone(),
            };
            let law_label = || match &identity.file {
                Some(file) => format!("{:?} in {file:?}", identity.law),
                None => format!("{:?}", identity.law),
            };
            if !binding.valid_names() {
                return Err(format!(
                    "invalid package, target, or exact test name for law {}",
                    law_label()
                )
                .into());
            }
            let mut ownership = Ownership::default();
            for selector in &owns {
                ownership.insert_selector(selector)?;
            }
            workspace.include_test(&binding.package, binding.target.as_deref())?;
            let resolved = ownership.resolve()?;
            workspace.include_ownership(&resolved)?;
            let discovered = discover(options, &resolved)?;
            workspace.ensure_current()?;
            if discovered
                .owned
                .iter()
                .any(|mutant| mutant.package != binding.package)
            {
                return Err(format!(
                    "law {} binds package {:?} but owns candidates in another Cargo package",
                    law_label(),
                    binding.package
                )
                .into());
            }
            Ok(Plan {
                identity,
                binding,
                resolved,
                mutants: discovered.owned,
                filter: discovered.excluded,
            })
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum TestCompletion {
    Passed,
    Failed,
    MissingOrAmbiguous,
}

fn completed_test(directory: &Path, log: &Path, test: &str) -> Result<TestCompletion, Failure> {
    let Some(log) = report_log(directory, log)? else {
        return Ok(TestCompletion::MissingOrAmbiguous);
    };
    let mut completion = None;
    let mut starts = 0;
    let mut named_cases = 0;
    let named_prefix = format!("test {test} ... ");
    for line in log.lines() {
        let line = line?;
        if line == "running 1 test" {
            starts += 1;
        }
        // --nocapture can interleave the callback's own output after the name.
        if line.starts_with(&named_prefix) {
            named_cases += 1;
        }
        let Some(summary) = line.strip_prefix("test result: ") else {
            continue;
        };
        if completion.is_some() {
            return Ok(TestCompletion::MissingOrAmbiguous);
        }
        let result = if summary.starts_with("ok. 1 passed; 0 failed; 0 ignored;") {
            TestCompletion::Passed
        } else if summary.starts_with("FAILED. 0 passed; 1 failed; 0 ignored;") {
            TestCompletion::Failed
        } else {
            TestCompletion::MissingOrAmbiguous
        };
        completion = Some(result);
    }
    if starts != 1 || named_cases != 1 {
        return Ok(TestCompletion::MissingOrAmbiguous);
    }
    Ok(completion.unwrap_or(TestCompletion::MissingOrAmbiguous))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LawBaseline {
    Passed,
    Failed,
    Timeout,
    SetupFailed,
    TestUnavailable,
    NoCandidates,
}

fn baseline(report: &Report, binding: &Binding) -> Result<LawBaseline, Failure> {
    match report.baseline {
        None => return Ok(LawBaseline::NoCandidates),
        Some(Baseline::Timeout) => return Ok(LawBaseline::Timeout),
        _ => {}
    }
    let log = report
        .baseline_log_path
        .as_ref()
        .ok_or("missing baseline log path")?;
    let completion = completed_test(&report.report_dir, log, &binding.test)?;
    Ok(match (report.baseline.as_ref(), completion) {
        (Some(Baseline::Passed), TestCompletion::Passed) => {
            let evidence = super::law_evidence(&report.report_dir, log)?;
            let conflicting = evidence.is_none_or(|evidence| {
                evidence.legacy.iter().any(|entry| entry.law == binding.law)
                    || evidence.routed.iter().any(|entry| {
                        entry.test == binding.test
                            && entry.supports_reproducible_detection(&binding.law)
                    })
            });
            if conflicting {
                LawBaseline::Failed
            } else {
                LawBaseline::Passed
            }
        }
        (Some(Baseline::Failed), TestCompletion::Failed) => LawBaseline::Failed,
        (Some(Baseline::Failed), _) => LawBaseline::SetupFailed,
        _ => LawBaseline::TestUnavailable,
    })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Caught,
    Survived,
    UnattributedFailure,
    Blocked,
    TestUnavailable,
    Unviable,
    Timeout,
}

fn evaluate(
    finding: &Finding,
    report_dir: &Path,
    binding: &Binding,
    require_reproducible: bool,
) -> Result<Verdict, Failure> {
    let result = match finding.status {
        MutantStatus::Unviable => return Ok(Verdict::Unviable),
        MutantStatus::Timeout => return Ok(Verdict::Timeout),
        MutantStatus::Caught => TestCompletion::Failed,
        MutantStatus::Survived => TestCompletion::Passed,
    };
    if completed_test(report_dir, &finding.log_path, &binding.test)? != result {
        return Ok(Verdict::TestUnavailable);
    }
    Ok(match finding.status {
        MutantStatus::Survived => Verdict::Survived,
        _ if !require_reproducible
            || finding.routed_evidence.iter().any(|entry| {
                entry.test == binding.test && entry.supports_reproducible_detection(&binding.law)
            }) =>
        {
            Verdict::Caught
        }
        _ => Verdict::UnattributedFailure,
    })
}

#[derive(Serialize)]
struct ReportBinding {
    #[serde(flatten)]
    binding: Binding,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
}

#[derive(Serialize)]
struct LawReport {
    binding: ReportBinding,
    baseline: LawBaseline,
    baseline_log: Option<PathBuf>,
    report: Report,
}

#[derive(Serialize)]
struct OwnerVerdict {
    #[serde(flatten)]
    identity: LawIdentity,
    status: Verdict,
}

#[derive(Serialize)]
#[serde(untagged)]
enum LawVerdicts {
    Explicit { laws: BTreeMap<String, Verdict> },
    Discovered { owners: Vec<OwnerVerdict> },
}

#[derive(Serialize)]
struct MutantReport {
    mutant: Mutant,
    status: Verdict,
    #[serde(flatten)]
    verdicts: LawVerdicts,
}

impl MutantReport {
    fn from_laws(mutant: Mutant, laws: BTreeMap<LawIdentity, Verdict>, discovered: bool) -> Self {
        let status = [
            Verdict::Caught,
            Verdict::Timeout,
            Verdict::TestUnavailable,
            Verdict::UnattributedFailure,
            Verdict::Survived,
            Verdict::Unviable,
            Verdict::Blocked,
        ]
        .into_iter()
        .find(|candidate| laws.values().any(|verdict| verdict == candidate))
        .expect("each planned mutant belongs to a law");
        let verdicts = if discovered {
            LawVerdicts::Discovered {
                owners: laws
                    .into_iter()
                    .map(|(identity, status)| OwnerVerdict { identity, status })
                    .collect(),
            }
        } else {
            LawVerdicts::Explicit {
                laws: laws
                    .into_iter()
                    .map(|(identity, status)| (identity.law, status))
                    .collect(),
            }
        };
        Self {
            mutant,
            status,
            verdicts,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Passed,
    Gaps,
    Inconclusive,
    Timeout,
    Provisional,
    NoMutants,
    NoViableMutants,
}

impl Status {
    fn exit_code(&self) -> i32 {
        match self {
            Self::Passed => 0,
            Self::Gaps => 1,
            Self::Inconclusive => 2,
            Self::Timeout => 3,
            Self::Provisional => 4,
            Self::NoMutants | Self::NoViableMutants => 5,
        }
    }
}

#[derive(Serialize)]
struct ResultReport {
    status: Status,
    provisional: bool,
    require_reproducible: bool,
    laws: Vec<LawReport>,
    findings: Vec<MutantReport>,
}

pub(super) fn run(options: &Options, inputs: &Inputs) -> Result<i32, Failure> {
    let mut workspace = WorkspaceInputs::load()?;
    let plans = plans(options, inputs, &mut workspace)?;
    fs::create_dir(&options.output).map_err(|error| {
        format!(
            "create fresh gap output directory {}: {error}",
            options.output.display()
        )
    })?;
    let output = options.output.canonicalize()?;
    let mut laws = Vec::new();
    let mut by_mutant = BTreeMap::<Mutant, BTreeMap<LawIdentity, Verdict>>::new();
    for (index, plan) in plans.into_iter().enumerate() {
        let directory = output.join(format!("law-{}", index + 1));
        fs::create_dir(&directory)?;
        // Runner baseline and every mutant use precisely the same test filter.
        workspace.ensure_current()?;
        let report = run_with_target(
            options,
            &plan.resolved,
            &directory,
            Some(RunSelection {
                mutants: &plan.mutants,
                filter: plan.filter,
            }),
            Some(&plan.binding),
        )?;
        workspace.ensure_current()?;
        let baseline = baseline(&report, &plan.binding)?;
        let baseline_log = report
            .baseline_log_path
            .as_ref()
            .map(|path| report.report_dir.join(path));
        if baseline == LawBaseline::Passed {
            for finding in &report.findings {
                let verdict = evaluate(
                    finding,
                    &report.report_dir,
                    &plan.binding,
                    options.require_reproducible,
                )?;
                by_mutant
                    .entry(finding.mutant.clone())
                    .or_default()
                    .insert(plan.identity.clone(), verdict);
            }
        } else {
            for mutant in plan.mutants {
                by_mutant
                    .entry(mutant)
                    .or_default()
                    .insert(plan.identity.clone(), Verdict::Blocked);
            }
        }
        laws.push(LawReport {
            binding: ReportBinding {
                binding: plan.binding,
                file: plan.identity.file,
            },
            baseline,
            baseline_log,
            report,
        });
    }

    let provisional = laws.iter().any(|law| {
        !matches!(
            law.baseline,
            LawBaseline::Passed | LawBaseline::NoCandidates
        )
    }) || by_mutant.values().any(|laws| {
        laws.values()
            .any(|verdict| matches!(verdict, Verdict::TestUnavailable | Verdict::Timeout))
    });
    let discovered = matches!(inputs, Inputs::Discovered { .. });
    let findings: Vec<_> = by_mutant
        .into_iter()
        .map(|(mutant, laws)| MutantReport::from_laws(mutant, laws, discovered))
        .collect();
    let has = |verdict| findings.iter().any(|finding| finding.status == verdict);
    let status = if has(Verdict::Timeout) {
        Status::Timeout
    } else if has(Verdict::TestUnavailable) {
        Status::Inconclusive
    } else if has(Verdict::Survived) || has(Verdict::UnattributedFailure) {
        Status::Gaps
    } else if provisional {
        Status::Provisional
    } else if findings.is_empty() {
        Status::NoMutants
    } else if !has(Verdict::Caught) {
        Status::NoViableMutants
    } else {
        Status::Passed
    };
    let exit_code = status.exit_code();
    let report = ResultReport {
        status,
        provisional,
        require_reproducible: options.require_reproducible,
        laws,
        findings,
    };
    workspace.ensure_current()?;
    publish(&output.join("report.json"), &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libtest_completion_requires_named_case_as_well_as_single_test_summary() {
        let directory = tempfile::tempdir().unwrap();
        let log = Path::new("unit.log");
        let pass = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out";
        fs::write(
            directory.path().join(log),
            format!("running 1 test\ntest irrelevant ... ok\n{pass}\n"),
        )
        .unwrap();
        assert_eq!(
            completed_test(directory.path(), log, "expected").unwrap(),
            TestCompletion::MissingOrAmbiguous
        );

        fs::write(
            directory.path().join(log),
            format!("running 1 test\ntest expected ... line from callback\nok\n{pass}\n"),
        )
        .unwrap();
        assert_eq!(
            completed_test(directory.path(), log, "expected").unwrap(),
            TestCompletion::Passed
        );

        fs::write(
            directory.path().join(log),
            format!("running 1 test\ntest expected ... ok\n{pass}\n{pass}\n"),
        )
        .unwrap();
        assert_eq!(
            completed_test(directory.path(), log, "expected").unwrap(),
            TestCompletion::MissingOrAmbiguous
        );
    }
}
