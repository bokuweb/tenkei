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
        ACTIVE_MUTATION_ENV, CALL_BUDGET_ENV, CALL_CUT_ENV, CALL_CUT_EXIT_CODE, CallBudget,
        CallCut, ProcessCallCut, RUNTIME_CAPTURE_ENV, RUNTIME_SITES_ENV,
        RUNTIME_VIOLATION_EXIT_CODE, RuntimeClassification, RuntimeDiagnostic, RuntimeEvidence,
        RuntimeRouteDiagnostic, call_budgets, classify_runtime, validates_call_cut,
    },
    process::{self, Completion},
};

const CAPTURE: &str = "runtime.ndjson";
const CALL_PLAN: &str = "runtime-call-plan.json";
const CALL_CUT: &str = "runtime-call-cut.ndjson";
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
    #[serde(skip_serializing_if = "Option::is_none")]
    test_completion: Option<TestCompletion>,
}

impl RunReport {
    fn passed(&self) -> bool {
        self.status == ProcessStatus::Passed
            && self
                .test_completion
                .is_none_or(|result| result == TestCompletion::Passed)
    }

    fn behavior_failed(&self) -> bool {
        match self.test_completion {
            None => self.exit_code == Some(i32::from(RUNTIME_VIOLATION_EXIT_CODE)),
            Some(TestCompletion::Failed) => self.exit_code == Some(101),
            Some(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum TestCompletion {
    Passed,
    Failed,
    Unavailable,
}

#[derive(Default)]
struct Recorded {
    traces: BTreeMap<ObservationRoute, RuntimeEvidence>,
    evidence: BTreeSet<RoutedLawEvidence>,
    call_cut: Option<CallCut>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    call_cut: Option<CallCut>,
}

#[derive(Serialize)]
struct Report {
    verdict: Verdict,
    baseline: [RunReport; 2],
    mutants: Vec<MutantReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original: Option<RunReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_check_error: Option<OriginalCheckError>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OriginalCheckError {
    OriginalFailed,
    InvalidCapture,
    MissingObservations,
    DifferentObservations,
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

fn read_call_cut(path: &Path) -> Result<Option<ProcessCallCut>, Box<dyn Error>> {
    let mut receipt = match read_snapshot(path) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut line = Vec::new();
    receipt.read_until(b'\n', &mut line)?;
    let Some(json) = line.strip_suffix(b"\n") else {
        return Err("incomplete runtime call cutoff receipt".into());
    };
    if !receipt.fill_buf()?.is_empty() {
        return Err("expected a single runtime call cutoff receipt".into());
    }
    Ok(Some(serde_json::from_slice(json)?))
}

fn completed_test(stdout: impl BufRead, test: &str) -> io::Result<TestCompletion> {
    use TestCompletion::*;

    let named = format!("test {test} ... ");
    let named_ok = format!("{named}ok");
    let named_failed = format!("{named}FAILED");
    let failed_list_entry = format!("    {test}");
    let mut started = false;
    let mut named_case = false;
    let mut case = None;
    let mut failed_list = false;
    let mut summary = None;
    for line in stdout.split(b'\n') {
        let line = line?;
        let line = line.strip_suffix(b"\r").unwrap_or(&line);
        if line == b"running 1 test" {
            if started {
                return Ok(Unavailable);
            }
            started = true;
        } else if line.ends_with(named_ok.as_bytes())
            || line.ends_with(named_failed.as_bytes())
            || line.starts_with(named.as_bytes())
        {
            if !started || named_case || summary.is_some() {
                return Ok(Unavailable);
            }
            named_case = true;
            if line.ends_with(named_ok.as_bytes()) || line.ends_with(b" ok") {
                case = Some(Passed);
            } else if line.ends_with(named_failed.as_bytes()) || line.ends_with(b" FAILED") {
                case = Some(Failed);
            }
        } else if named_case && summary.is_none() && matches!(line, b"ok" | b"FAILED") {
            // With --nocapture, older libtest output can put the case name
            // before the callback's output and its terminal status after it.
            // A standalone status takes precedence over the callback's suffix.
            case = Some(if line == b"ok" { Passed } else { Failed });
        } else if line == failed_list_entry.as_bytes() && case == Some(Failed) && summary.is_none()
        {
            if failed_list {
                return Ok(Unavailable);
            }
            failed_list = true;
        }
        if let Some(result) = line.strip_prefix(b"test result: ") {
            if !named_case || summary.is_some() {
                return Ok(Unavailable);
            }
            summary = Some(
                if result.starts_with(b"ok. 1 passed; 0 failed; 0 ignored; 0 measured;") {
                    Passed
                } else if result.starts_with(b"FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;")
                {
                    Failed
                } else {
                    Unavailable
                },
            );
        }
    }
    Ok(match (case, summary) {
        (Some(Passed), Some(Passed)) => Passed,
        (Some(Failed), Some(Failed)) if failed_list => Failed,
        _ => Unavailable,
    })
}

struct Runner<'a> {
    args: &'a [String],
    output: &'a Path,
    timeout: Duration,
    declared_sites: Option<&'a str>,
    law: Option<NamedLaw<'a>>,
}

#[derive(Clone, Copy)]
struct TestCommand<'a> {
    executable: &'a Path,
    directory: Option<&'a Path>,
}

fn execute(
    runner: &Runner<'_>,
    test: TestCommand<'_>,
    directory: String,
    active: Option<&str>,
    budgets: &[CallBudget],
) -> Result<Run, Box<dyn Error>> {
    let logs = runner.output.join(&directory);
    fs::create_dir(&logs)?;
    let mut command = Command::new(test.executable);
    command
        .env("RUST_TEST_NOCAPTURE", "1")
        .env(RUNTIME_CAPTURE_ENV, logs.join(CAPTURE))
        .env_remove(ACTIVE_MUTATION_ENV)
        .env_remove(RUNTIME_SITES_ENV)
        .env_remove(CALL_BUDGET_ENV)
        .env_remove(CALL_CUT_ENV)
        .stdin(Stdio::null())
        .stdout(File::create(logs.join(STDOUT))?)
        .stderr(File::create(logs.join(STDERR))?);
    if let Some(law) = runner.law {
        command.args([
            "--exact",
            law.test,
            "--nocapture",
            "--format",
            "pretty",
            "--color",
            "never",
        ]);
    } else {
        command.args(runner.args);
    }
    if let Some(directory) = test.directory {
        command.current_dir(directory);
    }
    if let Some(site) = active {
        command.env(ACTIVE_MUTATION_ENV, site);
    }
    if let Some(sites) = runner.declared_sites {
        command.env(RUNTIME_SITES_ENV, sites);
    }
    if !budgets.is_empty() {
        let plan = logs.join(CALL_PLAN);
        serde_json::to_writer(File::create_new(&plan)?, budgets)?;
        command
            .env(CALL_BUDGET_ENV, plan)
            .env(CALL_CUT_ENV, logs.join(CALL_CUT));
    }
    let (completion, pid) = process::run_with_id(&mut command, Some(runner.timeout))?;
    let (status, exit_code) = match completion {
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
        test_completion: runner.law.map(|_| TestCompletion::Unavailable),
    };
    let mut read = || {
        if let Some(law) = runner.law {
            report.test_completion = Some(completed_test(
                read_snapshot(&logs.join(STDOUT))?,
                law.test,
            )?);
        }
        let mut recorded = Recorded {
            traces: read_capture(&logs.join(CAPTURE), active)?,
            evidence: read_evidence(&logs)?,
            call_cut: None,
        };
        if let Some(law) = runner.law {
            recorded
                .traces
                .retain(|key, _| law.matches(&key.law, &key.test));
            recorded
                .evidence
                .retain(|record| law.matches(&record.witness.law, &record.test));
        }
        if !budgets.is_empty()
            && exit_code == Some(i32::from(CALL_CUT_EXIT_CODE))
            && report
                .test_completion
                .is_none_or(|status| status == TestCompletion::Unavailable)
            && let Some(receipt) = read_call_cut(&logs.join(CALL_CUT))?
            && receipt.pid == pid
        {
            let cut = receipt.cut;
            if runner
                .law
                .is_none_or(|law| law.matches(&cut.key.law, &cut.key.test))
                && active == Some(cut.active_site.as_str())
                && validates_call_cut(&cut, budgets)
                && !recorded.traces.contains_key(&cut.key)
                && !recorded.evidence.iter().any(|record| {
                    record.witness.law == cut.key.law
                        && record.test == cut.key.test
                        && record.route == cut.key.route
                })
            {
                recorded.call_cut = Some(cut);
            }
        }
        Ok::<_, Box<dyn Error>>(recorded)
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
        .any(|run| !run.report.passed() || !run.recorded.evidence.is_empty())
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

fn compare_original(original: &Run, clean: &Run) -> Option<OriginalCheckError> {
    if !original.report.passed() || !original.recorded.evidence.is_empty() {
        return Some(OriginalCheckError::OriginalFailed);
    }
    if original.report.capture_error.is_some() || clean.report.capture_error.is_some() {
        return Some(OriginalCheckError::InvalidCapture);
    }
    let original = &original.recorded.traces;
    let clean = &clean.recorded.traces;
    if original.is_empty() || clean.is_empty() {
        return Some(OriginalCheckError::MissingObservations);
    }
    let original = original
        .iter()
        .map(|(key, row)| (key, row.observation.digest()));
    let clean = clean
        .iter()
        .map(|(key, row)| (key, row.observation.digest()));
    (!original.eq(clean)).then_some(OriginalCheckError::DifferentObservations)
}

fn examine(site: String, run: Run, baseline: &[Run; 2]) -> MutantReport {
    let mut report = MutantReport {
        site,
        run: run.report,
        verdict: Verdict::Survived,
        diagnostic: None,
        evidence: Vec::new(),
        work_evidence: Vec::new(),
        call_cut: None,
    };
    report.verdict = match report.run.status {
        ProcessStatus::Timeout => Verdict::Timeout,
        ProcessStatus::Terminated => Verdict::UnattributedFailure,
        _ if report.run.capture_error.is_some() => Verdict::InvalidCapture,
        _ if run.recorded.call_cut.is_some() => {
            report.call_cut = run.recorded.call_cut;
            Verdict::Caught
        }
        _ => {
            let diagnostic = classify_runtime(
                &report.site,
                &baseline[0].recorded.traces,
                &baseline[1].recorded.traces,
                &run.recorded.traces,
            );
            let verdict = if report.run.passed() {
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
            } else if report.run.behavior_failed() && run.recorded.evidence.len() == 1 {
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
    let runner = Runner {
        args: &options.command[1..],
        output: &output,
        timeout: options.timeout,
        declared_sites: None,
        law: None,
    };
    let test = TestCommand {
        executable: Path::new(&options.command[0]),
        directory: None,
    };
    campaign(
        &output,
        None,
        options.sites,
        None,
        |directory, active, budgets| execute(&runner, test, directory, active, budgets),
    )
}

pub(crate) struct CargoRun<'a> {
    pub output: &'a Path,
    pub original: &'a Path,
    pub instrumented: &'a Path,
    pub relative_directory: &'a Path,
    pub args: &'a [String],
    pub sites: &'a [String],
    pub declared_sites: Option<&'a [String]>,
    pub timeout: Option<Duration>,
    pub law: Option<NamedLaw<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) struct NamedLaw<'a> {
    pub id: &'a str,
    pub test: &'a str,
}

impl NamedLaw<'_> {
    fn matches(self, law: &str, test: &str) -> bool {
        self.id == law && self.test == test
    }
}

pub(crate) fn run_cargo(
    config: CargoRun<'_>,
    mut prepare: impl FnMut() -> Result<tempfile::TempDir, Box<dyn Error>>,
) -> Result<u8, Box<dyn Error>> {
    if config.law.is_some() && !config.args.is_empty() {
        return Err("named Cargo law tests do not accept adapter arguments".into());
    }
    let declared_sites = config.declared_sites.unwrap_or(config.sites).join("\n");
    let runner = Runner {
        args: config.args,
        output: config.output,
        timeout: config
            .timeout
            .unwrap_or(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
        declared_sites: Some(&declared_sites),
        law: config.law,
    };
    let mut run_in_checkout = |executable, directory, active, budgets: &[CallBudget]| {
        let checkout = prepare()?;
        let working_directory = checkout.path().join(config.relative_directory);
        let test = TestCommand {
            executable,
            directory: Some(&working_directory),
        };
        execute(&runner, test, directory, active, budgets)
    };
    let original = run_in_checkout(config.original, "original".into(), None, &[])?;
    campaign(
        config.output,
        Some(original),
        config.sites.iter().map(String::as_str),
        config.law,
        |directory, active, budgets| {
            run_in_checkout(config.instrumented, directory, active, budgets)
        },
    )
}

fn campaign<'a>(
    output: &Path,
    original: Option<Run>,
    sites: impl IntoIterator<Item = &'a str>,
    law: Option<NamedLaw<'_>>,
    mut run: impl FnMut(String, Option<&'a str>, &[CallBudget]) -> Result<Run, Box<dyn Error>>,
) -> Result<u8, Box<dyn Error>> {
    let baseline = [
        run("clean".into(), None, &[])?,
        run("clean-repeat".into(), None, &[])?,
    ];
    let original_check_error = original.as_ref().and_then(|original| {
        baseline
            .iter()
            .find_map(|clean| compare_original(original, clean))
    });
    let mut verdict = if original_check_error.is_some() {
        Verdict::BaselineFailed
    } else {
        baseline_verdict(&baseline)
    };
    let mut mutants = Vec::new();
    if verdict == Verdict::Passed {
        for (index, site) in sites.into_iter().enumerate() {
            let budgets = call_budgets(
                site,
                &baseline[0].recorded.traces,
                &baseline[1].recorded.traces,
            );
            let run = run(format!("mutant-{}", index + 1), Some(site), &budgets)?;
            mutants.push(examine(site.into(), run, &baseline));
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
        original: original.map(|run| run.report),
        original_check_error,
    };
    let encoded = serde_json::to_string_pretty(&report)?;
    let mut saved = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output.join("report.json"))?;
    writeln!(saved, "{encoded}")?;
    if law.is_none() {
        println!("{encoded}");
    }
    Ok(verdict.exit())
}

#[cfg(test)]
mod tests {
    use std::env;

    use serde_json::{Value, json};
    use tenkei::{
        evidence::{EvidenceKind, LawEvidence, ObservationEvidence},
        mutation::MutationSwitch,
        registry::HistoryRoute,
    };

    use super::*;

    #[test]
    fn capture_fixture() {
        let Some(capture_path) = env::var_os(RUNTIME_CAPTURE_ENV) else {
            return;
        };
        let Ok(fixture) = fs::read("runtime-fixture.json") else {
            return;
        };
        File::create_new("write-from-run").expect("this execution gets a fresh directory");
        assert_eq!(
            env::var(RUNTIME_SITES_ENV).unwrap(),
            "comparison\ndownstream"
        );
        let fixture: Value = serde_json::from_slice(&fixture).unwrap();
        let directory = Path::new(&capture_path).parent().unwrap();
        let repeat = directory.ends_with("clean-repeat");
        let observation = if repeat && !fixture["repeat"].is_null() {
            &fixture["repeat"]
        } else {
            &fixture["first"]
        };
        let key = ObservationRoute {
            law: "fixture".into(),
            test: "adapter".into(),
            route: HistoryRoute::Constructed {
                name: "fixed".into(),
            },
        };
        let mut switch = MutationSwitch::from_environment().unwrap();
        if !directory.ends_with("original") && switch.choose("comparison", true, false) {
            switch.choose("downstream", true, true);
        }
        switch
            .evidence(ObservationEvidence::new(key, std::slice::from_ref(observation)).unwrap())
            .append_to_capture()
            .unwrap();
    }

    #[test]
    fn cargo_checks_both_instrumented_runs_against_the_original_observations() {
        let scratch = tempfile::tempdir().unwrap();
        let binary = env::current_exe().unwrap();
        let args = [
            "--exact".into(),
            "runtime_gap::tests::capture_fixture".into(),
        ];
        for (label, repeat, expected) in [("pass", 42, 1), ("unstable", 43, 4)] {
            let output = scratch.path().join(label);
            fs::create_dir(&output).unwrap();
            let code = run_cargo(
                CargoRun {
                    output: &output,
                    original: &binary,
                    instrumented: &binary,
                    relative_directory: Path::new("member"),
                    args: &args,
                    sites: &["comparison".into(), "downstream".into()],
                    declared_sites: None,
                    timeout: None,
                    law: None,
                },
                || {
                    let checkout = tempfile::tempdir_in(scratch.path())?;
                    let member = checkout.path().join("member");
                    fs::create_dir(&member)?;
                    fs::write(
                        member.join("runtime-fixture.json"),
                        json!({"first": 42, "repeat": repeat}).to_string(),
                    )?;
                    Ok(checkout)
                },
            )
            .unwrap();
            assert_eq!(code, expected);
            let report: Value =
                serde_json::from_slice(&fs::read(output.join("report.json")).unwrap()).unwrap();
            assert_eq!(report["original"]["directory"], "original");
            assert_eq!(report["original"]["status"], "passed");
            if label == "pass" {
                assert_eq!(report["verdict"], "survived");
                assert_eq!(
                    report["mutants"][0]["diagnostic"]["classification"],
                    "not_observed"
                );
                assert!(report.get("original_check_error").is_none());
            } else {
                assert_eq!(report["verdict"], "baseline_failed");
                assert_eq!(report["mutants"], json!([]));
                assert_eq!(report["original_check_error"], "different_observations");
                assert!(!output.join("mutant-1").exists());
            }
        }
    }

    const NAMED_TEST: &str = "runtime_gap::tests::named_capture_fixture";

    #[test]
    fn named_capture_fixture() {
        let Ok(mode) = fs::read_to_string("named-fixture.txt") else {
            return;
        };
        File::create_new("write-from-named-run").expect("this execution gets a fresh directory");
        assert_eq!(
            env::var(RUNTIME_SITES_ENV).unwrap(),
            "comparison\nunscheduled"
        );
        if mode == "bad-capture" {
            fs::write(env::var_os(RUNTIME_CAPTURE_ENV).unwrap(), b"{}\n").unwrap();
            return;
        }
        let mut switch = MutationSwitch::from_environment().unwrap();
        let value = switch.choose("comparison", true, false);
        let route = HistoryRoute::Constructed {
            name: "fixed".into(),
        };
        let key = ObservationRoute {
            law: if !value && mode == "wrong-trace" {
                "other"
            } else {
                "named"
            }
            .into(),
            test: NAMED_TEST.into(),
            route: route.clone(),
        };
        switch
            .evidence(ObservationEvidence::new(key, &[json!(value)]).unwrap())
            .append_to_capture()
            .unwrap();
        print!("fixture output without a newline ");
        if !value {
            eprintln!(
                "{}",
                RoutedLawEvidence {
                    test: if mode == "wrong-test" {
                        "other"
                    } else {
                        NAMED_TEST
                    }
                    .into(),
                    route,
                    kind: EvidenceKind::Behavior,
                    witness: LawEvidence {
                        law: if mode == "wrong-law" {
                            "other"
                        } else {
                            "named"
                        }
                        .into(),
                        checkpoint: "result".into(),
                        path: "value".into(),
                    },
                }
            );
            panic!("changed runtime observation");
        }
    }

    #[test]
    fn cargo_named_tests_require_exact_completion_and_selected_evidence() {
        let scratch = tempfile::tempdir().unwrap();
        let binary = env::current_exe().unwrap();
        for (mode, test, exit, verdict) in [
            ("attributed", NAMED_TEST, 0, "passed"),
            ("wrong-law", NAMED_TEST, 2, "unattributed_failure"),
            ("wrong-test", NAMED_TEST, 2, "unattributed_failure"),
            ("wrong-trace", NAMED_TEST, 2, "unattributed_failure"),
            ("bad-capture", NAMED_TEST, 4, "baseline_failed"),
            (
                "missing",
                "runtime_gap::tests::absent_fixture",
                4,
                "baseline_failed",
            ),
        ] {
            let output = scratch.path().join(mode);
            fs::create_dir(&output).unwrap();
            let code = run_cargo(
                CargoRun {
                    output: &output,
                    original: &binary,
                    instrumented: &binary,
                    relative_directory: Path::new(""),
                    args: &[],
                    sites: &["comparison".into()],
                    declared_sites: Some(&["comparison".into(), "unscheduled".into()]),
                    timeout: None,
                    law: Some(NamedLaw { id: "named", test }),
                },
                || {
                    let checkout = tempfile::tempdir_in(scratch.path())?;
                    fs::write(checkout.path().join("named-fixture.txt"), mode)?;
                    Ok(checkout)
                },
            )
            .unwrap();
            let report: Value =
                serde_json::from_slice(&fs::read(output.join("report.json")).unwrap()).unwrap();
            assert_eq!(code, exit, "{report}");
            assert_eq!(report["verdict"], verdict);
            if exit == 4 {
                assert_eq!(report["original"]["status"], "passed");
                if mode == "missing" {
                    assert_eq!(report["original"]["test_completion"], "unavailable");
                    assert_eq!(report["original_check_error"], "original_failed");
                } else {
                    assert_eq!(report["original"]["test_completion"], "passed");
                    assert_eq!(report["original_check_error"], "invalid_capture");
                }
                assert_eq!(report["mutants"], json!([]));
            } else {
                let mutant = &report["mutants"][0];
                assert_eq!(mutant["run"]["exit_code"], 101);
                assert_eq!(mutant["run"]["test_completion"], "failed");
                if exit == 0 {
                    assert_eq!(mutant["verdict"], "caught");
                    assert_eq!(mutant["evidence"][0]["witness"]["law"], "named");
                } else {
                    assert_eq!(mutant["verdict"], verdict);
                    assert!(mutant.get("evidence").is_none());
                }
            }
        }
    }

    const CUT_TEST: &str = "runtime_gap::tests::call_cut_fixture";

    #[test]
    fn call_cut_fixture() {
        let Ok(mode) = fs::read_to_string("call-cut-fixture.txt") else {
            return;
        };
        let key = ObservationRoute {
            law: "bounded".into(),
            test: CUT_TEST.into(),
            route: HistoryRoute::Constructed {
                name: "fixed".into(),
            },
        };
        let mut switch = MutationSwitch::from_environment().unwrap();
        let budget: Option<CallBudget> = env::var_os(CALL_BUDGET_ENV).map(|path| {
            let mut budgets: Vec<CallBudget> =
                serde_json::from_reader(File::open(path).unwrap()).unwrap();
            assert_eq!(budgets.len(), 1);
            budgets.pop().unwrap()
        });
        switch
            .enable_call_budget(key.clone(), budget.clone())
            .unwrap();
        let value = switch.choose("comparison", true, false);
        if value {
            switch
                .evidence(ObservationEvidence::new(key, &[json!(value)]).unwrap())
                .append_to_capture()
                .unwrap();
            assert!(env::var_os(CALL_CUT_ENV).is_none());
            return;
        }
        let budget = budget.unwrap();
        if mode == "actual" {
            loop {
                std::hint::black_box(switch.choose("unscheduled", true, true));
            }
        }
        let mut cut = CallCut {
            key,
            active_site: budget.active_site,
            limit: budget.limit,
            evaluations: budget.limit + 1,
            selected_infections: 1,
        };
        match mode.as_str() {
            "absent" => std::process::exit(i32::from(CALL_CUT_EXIT_CODE)),
            "wrong-route" => {
                cut.key.route = HistoryRoute::Constructed {
                    name: "unknown".into(),
                };
            }
            "noninfecting" => cut.selected_infections = 0,
            "contradictory" => {
                switch
                    .evidence(ObservationEvidence::new(cut.key.clone(), &[json!(value)]).unwrap())
                    .append_to_capture()
                    .unwrap();
            }
            _ => {}
        }
        let mut receipt = File::create_new(env::var_os(CALL_CUT_ENV).unwrap()).unwrap();
        let record = ProcessCallCut {
            pid: if mode == "wrong-process" {
                std::process::id() + 1
            } else {
                std::process::id()
            },
            cut,
        };
        match mode.as_str() {
            "malformed" => receipt.write_all(b"{}\n").unwrap(),
            "trailing" => {
                writeln!(receipt, "{}\n", serde_json::to_string(&record).unwrap()).unwrap()
            }
            _ => writeln!(receipt, "{}", serde_json::to_string(&record).unwrap()).unwrap(),
        }
        if mode == "timeout" {
            std::thread::sleep(Duration::from_secs(30));
        }
        std::process::exit(i32::from(CALL_CUT_EXIT_CODE))
    }

    #[test]
    fn named_cargo_only_counts_an_attributable_live_cut_as_caught() {
        let scratch = tempfile::tempdir().unwrap();
        let binary = env::current_exe().unwrap();
        for (mode, exit, verdict) in [
            ("actual", 0, "caught"),
            ("absent", 2, "unattributed_failure"),
            ("wrong-route", 2, "unattributed_failure"),
            ("wrong-process", 2, "unattributed_failure"),
            ("noninfecting", 2, "unattributed_failure"),
            ("contradictory", 2, "unattributed_failure"),
            ("malformed", 2, "invalid_capture"),
            ("trailing", 2, "invalid_capture"),
            ("timeout", 3, "timeout"),
        ] {
            let output = scratch.path().join(mode);
            fs::create_dir(&output).unwrap();
            let code = run_cargo(
                CargoRun {
                    output: &output,
                    original: &binary,
                    instrumented: &binary,
                    relative_directory: Path::new(""),
                    args: &[],
                    sites: &["comparison".into()],
                    declared_sites: None,
                    timeout: Some(Duration::from_millis(if mode == "timeout" {
                        500
                    } else {
                        5000
                    })),
                    law: Some(NamedLaw {
                        id: "bounded",
                        test: CUT_TEST,
                    }),
                },
                || {
                    let checkout = tempfile::tempdir_in(scratch.path())?;
                    fs::write(checkout.path().join("call-cut-fixture.txt"), mode)?;
                    Ok(checkout)
                },
            )
            .unwrap();
            let report: Value =
                serde_json::from_slice(&fs::read(output.join("report.json")).unwrap()).unwrap();
            assert_eq!(code, exit, "{mode}: {report}");
            let mutant = &report["mutants"][0];
            assert_eq!(mutant["verdict"], verdict, "{mode}: {report}");
            assert!(!output.join("original").join(CALL_PLAN).exists());
            assert!(!output.join("clean").join(CALL_PLAN).exists());
            assert!(!output.join("clean-repeat").join(CALL_PLAN).exists());
            assert!(output.join("mutant-1").join(CALL_PLAN).is_file());
            if mode == "actual" {
                assert_eq!(mutant["call_cut"]["evaluations"], 100_001);
                assert_eq!(mutant["call_cut"]["selected_infections"], 1);
            } else {
                assert!(mutant.get("call_cut").is_none());
            }
        }
    }

    #[test]
    fn named_completion_rejects_ignored_cases_and_disagreeing_summaries() {
        let pass = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;";
        let failure = "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured;";
        let ignored = "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured;";
        for text in [
            format!("running 1 test\ntest selected ... ignored\n{ignored}\n"),
            format!("running 1 test\ntest other ... ok\n{pass}\n"),
            format!("running 1 test\ntest selected ... ok\n    selected\n{failure}\n"),
            format!("running 1 test\ntest selected ... FAILED\n    other\n{failure}\n"),
            format!("running 1 test\ntest selected ... ok\n{pass}\n{pass}\n"),
            format!("test selected ... ok\nrunning 1 test\n{pass}\n"),
        ] {
            assert_eq!(
                completed_test(text.as_bytes(), "selected").unwrap(),
                TestCompletion::Unavailable
            );
        }
        for output in ["callback output", "callback says ok"] {
            let interleaved = format!(
                "running 1 test\ntest selected ... {output}\nFAILED\nfailures:\n    selected\n{failure}\n"
            );
            assert_eq!(
                completed_test(interleaved.as_bytes(), "selected").unwrap(),
                TestCompletion::Failed
            );
        }
    }
}
