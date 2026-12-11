use std::{
    collections::BTreeSet,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::{Deserialize, Serialize};

struct Options {
    output: PathBuf,
    files: BTreeSet<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, Box<dyn Error>> {
        let mut output = None;
        let mut files = BTreeSet::new();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--output" if output.is_none() && !value.is_empty() => {
                    output = Some(PathBuf::from(value));
                }
                "--file" if is_source_path(value) => {
                    files.insert(value.clone());
                }
                "--file" => {
                    return Err(
                        format!("expected an exact workspace-relative Rust path: {value}").into(),
                    );
                }
                _ => return Err(format!("invalid gap option: {flag}").into()),
            }
        }
        let output = output.ok_or("gap requires --output <new-directory>")?;
        if files.is_empty() {
            return Err("gap requires at least one --file <workspace-relative-source.rs>".into());
        }
        Ok(Self { output, files })
    }
}

fn is_source_path(path: &str) -> bool {
    path.ends_with(".rs")
        && !path.contains(['*', '?', '[', ']', '{', '}', '\\', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    line: usize,
    column: usize,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    start: Position,
    end: Position,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Mutant {
    file: String,
    span: Span,
    package: String,
    name: String,
    replacement: String,
    genre: String,
}

#[derive(Deserialize)]
enum Scenario {
    Baseline,
    Mutant(Mutant),
}

#[derive(Deserialize)]
enum Summary {
    Success,
    Failure,
    CaughtMutant,
    MissedMutant,
    Timeout,
    Unviable,
}

#[derive(Deserialize)]
struct Outcome {
    scenario: Scenario,
    summary: Summary,
    log_path: PathBuf,
    diff_path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Lab {
    outcomes: Vec<Outcome>,
    cargo_mutants_version: String,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum MutantStatus {
    Caught,
    Survived,
    Unviable,
    Timeout,
}

#[derive(Serialize)]
struct Finding {
    mutant: Mutant,
    status: MutantStatus,
    log_path: PathBuf,
    diff_path: Option<PathBuf>,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Baseline {
    Passed,
    Failed,
    Timeout,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Passed,
    Gaps,
    Timeout,
    BaselineFailed,
    NoMutants,
    NoViableMutants,
}

impl Status {
    fn codes(&self) -> (i32, i32) {
        match self {
            Self::Passed => (0, 0),
            Self::Gaps => (2, 1),
            Self::Timeout => (3, 3),
            Self::BaselineFailed => (4, 4),
            Self::NoMutants | Self::NoViableMutants => (0, 5),
        }
    }
}

#[derive(Serialize)]
struct Report {
    status: Status,
    baseline: Option<Baseline>,
    planned_mutants: usize,
    findings: Vec<Finding>,
    cargo_mutants_version: Option<String>,
    report_dir: PathBuf,
}

impl Report {
    fn read(report_dir: PathBuf, files: &BTreeSet<String>) -> Result<Self, Box<dyn Error>> {
        let planned: Vec<Mutant> = read_json(&report_dir.join("mutants.json"))?;
        if planned.iter().any(|mutant| !files.contains(&mutant.file)) {
            return Err("cargo-mutants selected a file outside the declared ownership".into());
        }
        let mut report = Self {
            status: Status::NoMutants,
            baseline: None,
            planned_mutants: planned.len(),
            findings: Vec::new(),
            cargo_mutants_version: None,
            report_dir,
        };
        if planned.is_empty() {
            return Ok(report);
        }
        let lab: Lab = read_json(&report.report_dir.join("outcomes.json"))?;
        report.cargo_mutants_version = Some(lab.cargo_mutants_version);
        for outcome in lab.outcomes {
            match outcome.scenario {
                Scenario::Baseline => {
                    if report.baseline.is_some() {
                        return Err("cargo-mutants returned multiple baseline outcomes".into());
                    }
                    report.baseline = Some(match outcome.summary {
                        Summary::Success => Baseline::Passed,
                        Summary::Failure => Baseline::Failed,
                        Summary::Timeout => Baseline::Timeout,
                        _ => {
                            return Err("cargo-mutants returned an invalid baseline outcome".into());
                        }
                    });
                }
                Scenario::Mutant(mutant) => report.findings.push(Finding {
                    mutant,
                    status: match outcome.summary {
                        Summary::CaughtMutant => MutantStatus::Caught,
                        Summary::MissedMutant => MutantStatus::Survived,
                        Summary::Unviable => MutantStatus::Unviable,
                        Summary::Timeout => MutantStatus::Timeout,
                        _ => {
                            return Err(
                                "cargo-mutants returned an unclassified mutant outcome".into()
                            );
                        }
                    },
                    log_path: outcome.log_path,
                    diff_path: outcome.diff_path,
                }),
            }
        }
        report
            .findings
            .sort_unstable_by(|a, b| a.mutant.cmp(&b.mutant));
        let Some(baseline) = &report.baseline else {
            return Err("cargo-mutants did not report a baseline outcome".into());
        };
        if *baseline != Baseline::Passed {
            if !report.findings.is_empty() {
                return Err(
                    "cargo-mutants reported mutant outcomes after a failed baseline".into(),
                );
            }
            report.status = Status::BaselineFailed;
            return Ok(report);
        }

        let mut planned = planned;
        planned.sort_unstable();
        if !planned
            .iter()
            .eq(report.findings.iter().map(|finding| &finding.mutant))
        {
            return Err("cargo-mutants outcomes do not cover the planned mutants".into());
        }
        report.status = if report
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Timeout)
        {
            Status::Timeout
        } else if report
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Survived)
        {
            Status::Gaps
        } else if report
            .findings
            .iter()
            .any(|finding| finding.status == MutantStatus::Caught)
        {
            Status::Passed
        } else {
            Status::NoViableMutants
        };
        Ok(report)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Box<dyn Error>> {
    let file = fs::File::open(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    serde_json::from_reader(io::BufReader::new(file))
        .map_err(|error| format!("parse {}: {error}", path.display()).into())
}

pub fn run(args: &[String]) -> Result<i32, Box<dyn Error>> {
    let options = Options::parse(args)?;
    fs::create_dir(&options.output).map_err(|error| {
        format!(
            "create fresh gap output directory {}: {error}",
            options.output.display()
        )
    })?;
    let output = options.output.canonicalize()?;
    let mut cargo = Command::new("cargo");
    cargo
        .args(["mutants", "--no-config", "--output"])
        .arg(&output)
        .args(options.files.iter().map(|file| format!("--file={file}")))
        .stdin(Stdio::null())
        .stdout(Stdio::from(io::stderr()));
    let status = cargo
        .status()
        .map_err(|error| format!("start cargo mutants: {error}"))?;
    let Some(code @ (0 | 2 | 3 | 4)) = status.code() else {
        return Err(format!("cargo mutants failed to run: {status}").into());
    };
    let report = Report::read(output.join("mutants.out"), &options.files)?;
    let (expected, exit) = report.status.codes();
    if code != expected {
        return Err(
            format!("cargo mutants exited with {code} but its report implies {expected}").into(),
        );
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(exit)
}
