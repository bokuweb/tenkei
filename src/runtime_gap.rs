use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::Serialize;
use tenkei::{
    evidence::{ObservationRoute, ROUTED_VIOLATION_PREFIX, RoutedLawEvidence},
    mutation::{
        ACTIVE_MUTATION_ENV, RUNTIME_CAPTURE_ENV, RUNTIME_VIOLATION_EXIT_CODE,
        RuntimeClassification, RuntimeDiagnostic, RuntimeEvidence, RuntimeRouteDiagnostic,
        classify_runtime,
    },
    process::{self, Completion},
};

const CAPTURE: &str = "runtime.ndjson";
const STDOUT: &str = "stdout.log";
const STDERR: &str = "stderr.log";
const DEFAULT_TIMEOUT_MS: u64 = 120_000;

struct Options<'a> {
    sites: Vec<&'a str>,
    output: PathBuf,
    timeout: Duration,
    command: &'a [String],
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, Box<dyn Error>> {
        let split = args
            .iter()
            .position(|arg| arg == "--")
            .ok_or("runtime-gap requires -- <test command>")?;
        let command = &args[split + 1..];
        if command.is_empty() {
            return Err("runtime-gap requires a test command".into());
        }
        let mut sites = Vec::new();
        let mut output = None;
        let mut timeout = None;
        for pair in args[..split].chunks(2) {
            let flag = &pair[0];
            let value = pair
                .get(1)
                .ok_or_else(|| format!("runtime-gap {flag} requires a value"))?;
            match flag.as_str() {
                "--site" => {
                    if value.trim().is_empty()
                        || value != value.trim()
                        || value.chars().any(char::is_control)
                    {
                        return Err("runtime-gap requires a nonblank mutation site name".into());
                    }
                    if sites.contains(&value.as_str()) {
                        return Err(format!("duplicate runtime-gap site {value:?}").into());
                    }
                    sites.push(value.as_str());
                }
                "--output" if output.is_none() => output = Some(PathBuf::from(value)),
                "--timeout-ms" if timeout.is_none() => {
                    let milliseconds = value.parse::<u64>()?;
                    if milliseconds == 0 {
                        return Err("runtime-gap timeout must be positive".into());
                    }
                    timeout = Some(Duration::from_millis(milliseconds));
                }
                _ => return Err(format!("unexpected runtime-gap option {flag:?}").into()),
            }
        }
        if sites.is_empty() {
            return Err("runtime-gap requires at least one --site".into());
        }
        Ok(Self {
            sites,
            output: output.ok_or("runtime-gap requires --output <fresh dir>")?,
            timeout: timeout.unwrap_or(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
            command,
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ProcessStatus {
    Passed,
    Failed,
    Terminated,
    Timeout,
}

#[derive(Serialize)]
struct RunReport {
    directory: String,
    status: ProcessStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_error: Option<String>,
}

#[derive(Default)]
struct Recorded {
    traces: BTreeMap<ObservationRoute, RuntimeEvidence>,
    evidence: BTreeSet<RoutedLawEvidence>,
}

struct Run {
    report: RunReport,
    recorded: Recorded,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Passed,
    Caught,
    Survived,
    UnattributedFailure,
    InvalidCapture,
    Timeout,
    BaselineFailed,
}

impl Verdict {
    fn exit(self) -> u8 {
        match self {
            Self::Passed | Self::Caught => 0,
            Self::Survived => 1,
            Self::UnattributedFailure | Self::InvalidCapture => 2,
            Self::Timeout => 3,
            Self::BaselineFailed => 4,
        }
    }
}

#[derive(Serialize)]
struct MutantReport {
    site: String,
    run: RunReport,
    verdict: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<RuntimeDiagnostic>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<RoutedLawEvidence>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    work_evidence: Vec<RuntimeRouteDiagnostic>,
}

#[derive(Serialize)]
struct Report {
    verdict: Verdict,
    baseline: [RunReport; 2],
    mutants: Vec<MutantReport>,
}

fn read_snapshot(path: &Path) -> io::Result<impl BufRead> {
    fn nonregular() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "expected a regular file")
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(nonregular());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(nonregular());
    }
    Ok(BufReader::new(file.take(metadata.len())))
}

fn read_capture(
    file: &Path,
    active: Option<&str>,
) -> Result<BTreeMap<ObservationRoute, RuntimeEvidence>, Box<dyn Error>> {
    let mut reader = match read_snapshot(file) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    let mut records = BTreeMap::new();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if !line.ends_with(b"\n") {
            return Err("incomplete runtime capture record".into());
        }
        let row: RuntimeEvidence = serde_json::from_slice(&line)?;
        line.clear();
        if !row.is_valid() {
            return Err("invalid runtime capture record".into());
        }
        if row.active.as_deref() != active {
            return Err("runtime capture does not match the requested active site".into());
        }
        let key = row.observation.key().clone();
        if records.insert(key, row).is_some() {
            return Err("duplicate runtime capture route".into());
        }
    }
    Ok(records)
}

fn read_evidence(logs: &Path) -> Result<BTreeSet<RoutedLawEvidence>, Box<dyn Error>> {
    let mut evidence = BTreeSet::new();
    for file in [STDOUT, STDERR] {
        for line in read_snapshot(&logs.join(file))?.split(b'\n') {
            let line = line?;
            let candidate = line.trim_ascii_start();
            if candidate.starts_with(ROUTED_VIOLATION_PREFIX.as_bytes())
                && let Some(record) =
                    RoutedLawEvidence::parse_line(std::str::from_utf8(candidate)?)?
                && record.supports_reproducible_detection(&record.witness.law)
            {
                evidence.insert(record);
            }
        }
    }
    Ok(evidence)
}

fn execute(
    options: &Options<'_>,
    output: &Path,
    directory: String,
    active: Option<&str>,
) -> Result<Run, Box<dyn Error>> {
    let logs = output.join(&directory);
    fs::create_dir(&logs)?;
    let mut command = Command::new(&options.command[0]);
    command
        .args(&options.command[1..])
        .env("RUST_TEST_NOCAPTURE", "1")
        .env(RUNTIME_CAPTURE_ENV, logs.join(CAPTURE))
        .env_remove(ACTIVE_MUTATION_ENV)
        .stdin(Stdio::null())
        .stdout(File::create(logs.join(STDOUT))?)
        .stderr(File::create(logs.join(STDERR))?);
    if let Some(site) = active {
        command.env(ACTIVE_MUTATION_ENV, site);
    }
    let (status, exit_code) = match process::run(&mut command, Some(options.timeout))? {
        Completion::TimedOut => (ProcessStatus::Timeout, None),
        Completion::Exited(status) if status.success() => (ProcessStatus::Passed, status.code()),
        Completion::Exited(status) if status.code().is_some() => {
            (ProcessStatus::Failed, status.code())
        }
        Completion::Exited(_) => (ProcessStatus::Terminated, None),
    };
    let mut report = RunReport {
        directory,
        status,
        exit_code,
        capture_error: None,
    };
    let read = || {
        Ok::<_, Box<dyn Error>>(Recorded {
            traces: read_capture(&logs.join(CAPTURE), active)?,
            evidence: read_evidence(&logs)?,
        })
    };
    let recorded = if matches!(status, ProcessStatus::Passed | ProcessStatus::Failed) {
        match read() {
            Ok(recorded) => recorded,
            Err(error) => {
                report.capture_error = Some(error.to_string());
                Recorded::default()
            }
        }
    } else {
        Recorded::default()
    };
    Ok(Run { report, recorded })
}

fn baseline_verdict(baseline: &[Run; 2]) -> Verdict {
    if baseline
        .iter()
        .any(|run| run.report.status != ProcessStatus::Passed || !run.recorded.evidence.is_empty())
    {
        Verdict::BaselineFailed
    } else if baseline
        .iter()
        .any(|run| run.report.capture_error.is_some())
    {
        Verdict::InvalidCapture
    } else {
        Verdict::Passed
    }
}

fn examine(site: String, run: Run, baseline: &[Run; 2]) -> MutantReport {
    let mut report = MutantReport {
        site,
        run: run.report,
        verdict: Verdict::Survived,
        diagnostic: None,
        evidence: Vec::new(),
        work_evidence: Vec::new(),
    };
    report.verdict = match report.run.status {
        ProcessStatus::Timeout => Verdict::Timeout,
        ProcessStatus::Terminated => Verdict::UnattributedFailure,
        _ if report.run.capture_error.is_some() => Verdict::InvalidCapture,
        status => {
            let diagnostic = classify_runtime(
                &report.site,
                &baseline[0].recorded.traces,
                &baseline[1].recorded.traces,
                &run.recorded.traces,
            );
            let verdict = if status == ProcessStatus::Passed {
                if diagnostic
                    .routes
                    .iter()
                    .any(|route| route.work.as_ref().is_some_and(|work| work.exceeded))
                {
                    report.work_evidence = diagnostic
                        .routes
                        .into_iter()
                        .filter(|route| route.work.as_ref().is_some_and(|work| work.exceeded))
                        .collect();
                    report.verdict = Verdict::Caught;
                    return report;
                }
                Verdict::Survived
            } else if report.run.exit_code == Some(i32::from(RUNTIME_VIOLATION_EXIT_CODE))
                && run.recorded.evidence.len() == 1
            {
                report.evidence = run
                    .recorded
                    .evidence
                    .into_iter()
                    .filter(|record| {
                        diagnostic.routes.iter().any(|route| {
                            route.classification == RuntimeClassification::NotJudged
                                && route.key.law == record.witness.law
                                && route.key.test == record.test
                                && route.key.route == record.route
                        })
                    })
                    .collect();
                if report.evidence.is_empty() {
                    Verdict::UnattributedFailure
                } else {
                    Verdict::Caught
                }
            } else {
                Verdict::UnattributedFailure
            };
            if verdict != Verdict::Caught {
                report.diagnostic = Some(diagnostic);
            }
            verdict
        }
    };
    report
}

pub fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
    let options = Options::parse(args)?;
    fs::create_dir(&options.output)?;
    let output = fs::canonicalize(&options.output)?;
    let baseline = [
        execute(&options, &output, "clean".into(), None)?,
        execute(&options, &output, "clean-repeat".into(), None)?,
    ];
    let mut verdict = baseline_verdict(&baseline);
    let mut mutants = Vec::new();
    if verdict == Verdict::Passed {
        for (index, site) in options.sites.iter().enumerate() {
            let run = execute(
                &options,
                &output,
                format!("mutant-{}", index + 1),
                Some(site),
            )?;
            mutants.push(examine((*site).into(), run, &baseline));
        }
        if let Some(worst) = mutants.iter().max_by_key(|mutant| mutant.verdict.exit())
            && worst.verdict != Verdict::Caught
        {
            verdict = worst.verdict;
        }
    }
    let report = Report {
        verdict,
        baseline: baseline.map(|run| run.report),
        mutants,
    };
    let encoded = serde_json::to_string_pretty(&report)?;
    let mut saved = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output.join("report.json"))?;
    writeln!(saved, "{encoded}")?;
    println!("{encoded}");
    Ok(verdict.exit())
}
