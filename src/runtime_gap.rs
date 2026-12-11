mod cache;

use crate::node_inputs;

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use tenkei::{
    evidence::{ObservationRoute, ROUTED_VIOLATION_PREFIX, RoutedLawEvidence},
    mutation::{
        ACTIVE_MUTATION_ENV, CALL_BUDGET_ENV, CALL_CUT_ENV, CALL_CUT_EXIT_CODE, CallBudgetBaseline,
        CallCut, CallCutJudgment, CallPlan, PROGRESS_CUT_ENV, PROGRESS_CUT_EXIT_CODE,
        PROGRESS_PLAN_ENV, ProcessCallCut, ProcessProgressCut, ProgressCut, ProgressPlan,
        RUNTIME_CAPTURE_ENV, RUNTIME_SITES_ENV, RUNTIME_VIOLATION_EXIT_CODE, RuntimeClassification,
        RuntimeDiagnostic, RuntimeEvidence, RuntimeRouteDiagnostic, RuntimeRouteWork,
        UnjudgedCallCutReason, call_budgets, classify_runtime, progress_routes, runtime_route_work,
        test_call_baseline, test_call_budget, validates_progress_cut,
    },
    process::{self, Completion},
};

const CAPTURE: &str = "runtime.ndjson";
const CALL_PLAN: &str = "runtime-call-plan.json";
const CALL_CUT: &str = "runtime-call-cut.ndjson";
const PROGRESS_PLAN: &str = "runtime-progress-plan.json";
const PROGRESS_CUT: &str = "runtime-progress-cut.ndjson";
const STDOUT: &str = "stdout.log";
const STDERR: &str = "stderr.log";
const DEFAULT_TIMEOUT_MS: u64 = 120_000;

struct Options<'a> {
    sites: Vec<&'a str>,
    output: PathBuf,
    timeout: Duration,
    command: &'a [String],
    node_inputs: Option<node_inputs::Preload>,
    node_cache: Option<PathBuf>,
    audit: Option<AuditSelection>,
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
        let mut node_inputs = None;
        let mut node_cache = None;
        let mut audit_reuse = false;
        let mut audit_sample = None;
        let mut audit_seed = None;
        let mut arguments = args[..split].iter();
        while let Some(flag) = arguments.next() {
            if flag == "--audit-reuse" {
                if audit_reuse {
                    return Err("duplicate runtime-gap --audit-reuse".into());
                }
                audit_reuse = true;
                continue;
            }
            let value = arguments
                .next()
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
                "--node-inputs" if node_inputs.is_none() => {
                    node_inputs = Some(node_inputs::Preload::new(Path::new(value))?);
                }
                "--node-cache" if node_cache.is_none() => {
                    node_cache = Some(PathBuf::from(value));
                }
                "--audit-sample" if audit_sample.is_none() => {
                    let percent = value
                        .parse::<u8>()
                        .ok()
                        .filter(|percent| (1..=100).contains(percent))
                        .ok_or("runtime-gap --audit-sample must be an integer from 1 to 100")?;
                    audit_sample = Some(percent);
                }
                "--audit-seed" if audit_seed.is_none() => {
                    audit_seed = Some(
                        value
                            .parse::<u64>()
                            .map_err(|_| "runtime-gap --audit-seed requires a u64")?,
                    );
                }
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
        if node_cache.is_some() && node_inputs.is_none() {
            return Err("runtime-gap --node-cache requires --node-inputs".into());
        }
        if audit_reuse && audit_sample.is_some() {
            return Err(
                "runtime-gap --audit-reuse and --audit-sample are mutually exclusive".into(),
            );
        }
        if audit_seed.is_some() && audit_sample.is_none() {
            return Err("runtime-gap --audit-seed requires --audit-sample".into());
        }
        let audit = audit_sample
            .or(audit_reuse.then_some(100))
            .map(|percent| AuditSelection {
                percent,
                seed: audit_seed.unwrap_or(0),
            });
        if audit.is_some() && node_cache.is_none() {
            return Err("runtime-gap auditing requires --node-cache".into());
        }
        Ok(Self {
            sites,
            output: output.ok_or("runtime-gap requires --output <fresh dir>")?,
            timeout: timeout.unwrap_or(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
            command,
            node_inputs,
            node_cache,
            audit,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    node_inputs: Option<node_inputs::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache: Option<CacheStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_audit: Option<CacheAudit>,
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

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum CacheStatus {
    Hit,
    Miss,
    Audited,
}

#[derive(Clone, Copy)]
struct AuditSelection {
    percent: u8,
    seed: u64,
}

impl AuditSelection {
    fn selects(self, active: Option<&str>) -> bool {
        let mut hash = Sha256::new();
        hash.update(self.seed.to_le_bytes());
        match active {
            Some(site) => {
                hash.update(b"mutant\0");
                hash.update(site.as_bytes());
            }
            None => hash.update(b"baseline\0"),
        }
        let mut prefix = [0; 8];
        prefix.copy_from_slice(&hash.finalize()[..8]);
        u128::from(u64::from_be_bytes(prefix)) * 100 < (u128::from(self.percent) << 64)
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum AuditOutcome {
    Matched,
    Mismatch,
    Inconclusive,
}

#[derive(Serialize)]
struct CacheAudit {
    outcome: AuditOutcome,
    cached_directory: PathBuf,
    quarantined: bool,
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
    capture: CapturedRoutes,
    evidence: BTreeSet<RoutedLawEvidence>,
    call_cut: Option<VerifiedCallCut>,
    progress_cut: Option<ProgressCut>,
}

enum VerifiedCallCut {
    Caught(CallCut),
    Unjudged(UnjudgedCallCut),
}

#[derive(Serialize)]
struct UnjudgedCallCut {
    reason: UnjudgedCallCutReason,
    cut: CallCut,
}

impl Recorded {
    fn pending_at(&self, key: &ObservationRoute) -> bool {
        !self.capture.rows.contains_key(key)
            && !self.evidence.iter().any(|record| {
                record.witness.law == key.law
                    && record.test == key.test
                    && record.route == key.route
            })
    }
}

struct Run {
    report: RunReport,
    recorded: Recorded,
    pending_cache: Option<PendingCache>,
}

struct PendingCache {
    plan: Vec<u8>,
    receipt: cache::Receipt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Passed,
    Caught,
    Superseded,
    Survived,
    UnattributedFailure,
    InvalidCapture,
    Timeout,
    BaselineFailed,
}

impl Verdict {
    pub(crate) fn exit(self) -> u8 {
        match self {
            Self::Passed | Self::Caught | Self::Superseded => 0,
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    clocked_call_cut: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unjudged_call_cut: Option<UnjudgedCallCut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress_cut: Option<ProgressCut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aggregate_cut: Option<AggregateCut>,
}

#[derive(Serialize)]
struct AggregateCut {
    limit: u128,
    reached: u128,
    routes: Vec<RuntimeRouteWork>,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped_sites: Vec<String>,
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

#[derive(Default)]
struct CapturedRoutes {
    rows: BTreeMap<ObservationRoute, RuntimeEvidence>,
    order: Vec<ObservationRoute>,
}

impl CapturedRoutes {
    fn retain_law(&mut self, law: NamedLaw<'_>) {
        self.rows.retain(|key, _| law.matches(&key.law, &key.test));
        self.order.retain(|key| law.matches(&key.law, &key.test));
    }

    fn ordered(&self) -> Vec<&RuntimeEvidence> {
        self.order.iter().map(|key| &self.rows[key]).collect()
    }

    fn clocked(&self) -> bool {
        self.rows.values().any(|row| row.clocked)
    }

    fn unbounded(&self) -> bool {
        self.rows.values().any(|row| !row.bounded_calls)
    }

    fn judge_call_cut(&self, receipt: &ProcessCallCut, plan: &CallPlan) -> Option<CallCutJudgment> {
        if matches!(plan, CallPlan::Route(_)) {
            return plan.judge_cut(&receipt.cut, receipt.clocked);
        }
        if !self.supports_test_cut(&receipt.cut) {
            return None;
        }
        match plan.judge_cut(&receipt.cut, receipt.clocked || self.clocked()) {
            Some(CallCutJudgment::Caught) if self.unbounded() => Some(CallCutJudgment::Unjudged(
                UnjudgedCallCutReason::UnboundedExecution,
            )),
            judgment => judgment,
        }
    }

    fn supports_test_cut(&self, cut: &CallCut) -> bool {
        let (mut calls, mut selected_infections) = (0u128, 0u128);
        for (key, row) in self.rows.iter().filter(|(_, row)| row.bounded_calls) {
            if cut.key.law != key.law || cut.key.test != key.test {
                continue;
            }
            calls += row
                .sites
                .values()
                .map(|count| u128::from(count.evaluations))
                .sum::<u128>();
            selected_infections += row
                .sites
                .get(&cut.active_site)
                .map_or(0, |count| u128::from(count.infections));
        }
        let limit = u128::from(cut.limit);
        let receipt_infections = u128::from(cut.selected_infections);
        calls <= limit
            && selected_infections <= receipt_infections
            && receipt_infections - selected_infections <= limit - calls
    }
}

fn read_capture(file: &Path, active: Option<&str>) -> Result<CapturedRoutes, Box<dyn Error>> {
    let mut reader = match read_snapshot(file) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(CapturedRoutes::default());
        }
        Err(error) => return Err(error.into()),
    };
    let mut records = CapturedRoutes::default();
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
        if records.rows.insert(key.clone(), row).is_some() {
            return Err("duplicate runtime capture route".into());
        }
        records.order.push(key);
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

fn read_cut<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Box<dyn Error>> {
    let mut receipt = match read_snapshot(path) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut line = Vec::new();
    receipt.read_until(b'\n', &mut line)?;
    let Some(json) = line.strip_suffix(b"\n") else {
        return Err("incomplete runtime cutoff receipt".into());
    };
    if !receipt.fill_buf()?.is_empty() {
        return Err("expected a single runtime cutoff receipt".into());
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
    node_inputs: Option<&'a node_inputs::Preload>,
    node_cache: Option<&'a cache::Cache>,
    cache_requested: bool,
    audit: Option<AuditSelection>,
}

#[derive(Clone, Copy)]
struct TestCommand<'a> {
    executable: &'a Path,
    directory: Option<&'a Path>,
}

#[derive(Default)]
struct RunPlans {
    calls: CallPlan,
    progress: Option<ProgressPlan>,
}

#[derive(Clone, Copy)]
struct CompletedRun {
    status: ProcessStatus,
    exit_code: Option<i32>,
    pid: u32,
}

impl CompletedRun {
    fn new(completion: Completion, pid: u32) -> Self {
        let (status, exit_code) = match completion {
            Completion::TimedOut => (ProcessStatus::Timeout, None),
            Completion::Exited(status) if status.success() => {
                (ProcessStatus::Passed, status.code())
            }
            Completion::Exited(status) if status.code().is_some() => {
                (ProcessStatus::Failed, status.code())
            }
            Completion::Exited(_) => (ProcessStatus::Terminated, None),
        };
        Self {
            status,
            exit_code,
            pid,
        }
    }

    fn cached(receipt: &cache::Receipt) -> Self {
        Self {
            status: if receipt.exit_code == 0 {
                ProcessStatus::Passed
            } else {
                ProcessStatus::Failed
            },
            exit_code: Some(receipt.exit_code),
            pid: receipt.pid,
        }
    }
}

fn cache_eligible(run: &Run, active: Option<&str>) -> bool {
    if run.report.capture_error.is_some()
        || run.recorded.capture.rows.is_empty()
        || !run
            .report
            .node_inputs
            .as_ref()
            .is_some_and(node_inputs::Report::stable)
    {
        return false;
    }
    match run.report.exit_code {
        Some(0) => run.report.passed() && run.recorded.evidence.is_empty(),
        Some(code) if code == i32::from(RUNTIME_VIOLATION_EXIT_CODE) && active.is_some() => {
            run.report.behavior_failed() && !run.recorded.evidence.is_empty()
        }
        _ => false,
    }
}

fn execute(
    runner: &Runner<'_>,
    test: TestCommand<'_>,
    directory: String,
    active: Option<&str>,
    plans: &RunPlans,
) -> Result<Run, Box<dyn Error>> {
    let logs = runner.output.join(&directory);
    let cache_plan = runner.node_cache.and_then(|_| plans.cache_key());
    fs::create_dir(&logs)?;
    let mut command = Command::new(test.executable);
    command
        .env("RUST_TEST_NOCAPTURE", "1")
        .env(RUNTIME_CAPTURE_ENV, logs.join(CAPTURE))
        .env_remove(ACTIVE_MUTATION_ENV)
        .env_remove(RUNTIME_SITES_ENV)
        .env_remove(CALL_BUDGET_ENV)
        .env_remove(CALL_CUT_ENV)
        .env_remove(PROGRESS_PLAN_ENV)
        .env_remove(PROGRESS_CUT_ENV)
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
    if !plans.calls.is_empty() {
        let plan = logs.join(CALL_PLAN);
        serde_json::to_writer(File::create_new(&plan)?, &plans.calls)?;
        command
            .env(CALL_BUDGET_ENV, plan)
            .env(CALL_CUT_ENV, logs.join(CALL_CUT));
    }
    if let Some(progress) = &plans.progress {
        let plan = logs.join(PROGRESS_PLAN);
        serde_json::to_writer(File::create_new(&plan)?, progress)?;
        command
            .env(PROGRESS_PLAN_ENV, plan)
            .env(PROGRESS_CUT_ENV, logs.join(PROGRESS_CUT));
    }
    let journal = logs.join(node_inputs::JOURNAL);
    if let Some(preload) = runner.node_inputs {
        preload.configure(&mut command, &journal)?;
    }
    let (completion, pid) = process::run_with_id(&mut command, Some(runner.timeout))?;
    let completed = CompletedRun::new(completion, pid);
    let mut run = read_run(runner, &logs, directory.clone(), active, plans, completed);
    if runner.cache_requested {
        run.report.cache = Some(CacheStatus::Miss);
    }
    if let Some(plan) = cache_plan
        && cache_eligible(&run, active)
        && let Some(exit_code) = completed.exit_code
    {
        run.pending_cache = Some(PendingCache {
            plan,
            receipt: cache::Receipt { pid, exit_code },
        });
    }
    Ok(run)
}

fn read_run(
    runner: &Runner<'_>,
    logs: &Path,
    directory: String,
    active: Option<&str>,
    plans: &RunPlans,
    completed: CompletedRun,
) -> Run {
    let CompletedRun {
        status,
        exit_code,
        pid,
    } = completed;
    let journal = logs.join(node_inputs::JOURNAL);
    let mut report = RunReport {
        directory,
        status,
        exit_code,
        capture_error: None,
        test_completion: runner.law.map(|_| TestCompletion::Unavailable),
        node_inputs: runner.node_inputs.map(|_| node_inputs::check(&journal)),
        cache: None,
        cache_audit: None,
    };
    let mut read = || {
        if let Some(law) = runner.law {
            report.test_completion = Some(completed_test(
                read_snapshot(&logs.join(STDOUT))?,
                law.test,
            )?);
        }
        let mut recorded = Recorded {
            capture: read_capture(&logs.join(CAPTURE), active)?,
            evidence: read_evidence(logs)?,
            call_cut: None,
            progress_cut: None,
        };
        if let Some(law) = runner.law {
            recorded.capture.retain_law(law);
            recorded
                .evidence
                .retain(|record| law.matches(&record.witness.law, &record.test));
        }
        if report
            .test_completion
            .is_none_or(|status| status == TestCompletion::Unavailable)
        {
            let is_pending = |key: &ObservationRoute, site: &str| {
                runner
                    .law
                    .is_none_or(|law| law.matches(&key.law, &key.test))
                    && active == Some(site)
                    && recorded.pending_at(key)
            };
            match exit_code {
                Some(code) if code == i32::from(CALL_CUT_EXIT_CODE) && !plans.calls.is_empty() => {
                    if let Some(receipt) = read_cut::<ProcessCallCut>(&logs.join(CALL_CUT))?
                        && receipt.pid == pid
                        && is_pending(&receipt.cut.key, &receipt.cut.active_site)
                        && let Some(judgment) =
                            recorded.capture.judge_call_cut(&receipt, &plans.calls)
                    {
                        recorded.call_cut = Some(match judgment {
                            CallCutJudgment::Caught => VerifiedCallCut::Caught(receipt.cut),
                            CallCutJudgment::Unjudged(reason) => {
                                VerifiedCallCut::Unjudged(UnjudgedCallCut {
                                    reason,
                                    cut: receipt.cut,
                                })
                            }
                        });
                    }
                }
                Some(code) if code == i32::from(PROGRESS_CUT_EXIT_CODE) => {
                    if let Some(plan) = &plans.progress
                        && let Some(receipt) =
                            read_cut::<ProcessProgressCut>(&logs.join(PROGRESS_CUT))?
                        && receipt.pid == pid
                        && is_pending(&receipt.cut.key, &receipt.cut.active_site)
                        && validates_progress_cut(&receipt.cut, plan)
                    {
                        recorded.progress_cut = Some(receipt.cut);
                    }
                }
                _ => {}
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
    Run {
        report,
        recorded,
        pending_cache: None,
    }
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
    let original = &original.recorded.capture.rows;
    let clean = &clean.recorded.capture.rows;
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
        clocked_call_cut: false,
        unjudged_call_cut: None,
        progress_cut: None,
        aggregate_cut: None,
    };
    report.verdict = match report.run.status {
        ProcessStatus::Timeout => Verdict::Timeout,
        ProcessStatus::Terminated => Verdict::UnattributedFailure,
        _ if report.run.capture_error.is_some() => Verdict::InvalidCapture,
        _ if let Some(cut) = run.recorded.call_cut => match cut {
            VerifiedCallCut::Caught(cut) => {
                report.call_cut = Some(cut);
                Verdict::Caught
            }
            VerifiedCallCut::Unjudged(cut) => {
                report.clocked_call_cut = matches!(
                    cut.reason,
                    UnjudgedCallCutReason::ClockedBaseline
                        | UnjudgedCallCutReason::ClockedExecution
                );
                report.unjudged_call_cut = Some(cut);
                Verdict::Survived
            }
        },
        _ if run.recorded.progress_cut.is_some() => {
            report.progress_cut = run.recorded.progress_cut;
            Verdict::Caught
        }
        _ => {
            let diagnostic = classify_runtime(
                &report.site,
                &baseline[0].recorded.capture.rows,
                &baseline[1].recorded.capture.rows,
                &run.recorded.capture.rows,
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

impl RunPlans {
    fn cache_key(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&(&self.calls, &self.progress)).ok()
    }
}

fn cache_lane<'a>(directory: &'a str, active: Option<&str>) -> &'a str {
    if active.is_some() {
        "mutant"
    } else {
        directory
    }
}

fn restore_run(
    runner: &Runner<'_>,
    directory: &str,
    active: Option<&str>,
    plans: &RunPlans,
    plan: &[u8],
) -> Option<(Run, tempfile::TempDir)> {
    let lane = cache_lane(directory, active);
    let (receipt, staged) = runner
        .node_cache?
        .restore(lane, active, plan, runner.output)?;
    let mut run = read_run(
        runner,
        staged.path(),
        directory.to_owned(),
        active,
        plans,
        CompletedRun::cached(&receipt),
    );
    if !cache_eligible(&run, active) {
        return None;
    }
    run.report.cache = Some(CacheStatus::Hit);
    Some((run, staged))
}

fn store_run(
    runner: &Runner<'_>,
    directory: &str,
    active: Option<&str>,
    pending: Option<PendingCache>,
) {
    if let (Some(cache), Some(PendingCache { plan, receipt })) = (runner.node_cache, pending) {
        let lane = cache_lane(directory, active);
        let _ = cache.store(lane, active, &plan, &runner.output.join(directory), receipt);
    }
}

fn same_clean_routes(first: &Run, repeat: &Run) -> bool {
    let first = &first.recorded.capture;
    let repeat = &repeat.recorded.capture;
    first.rows == repeat.rows && first.order == repeat.order
}

fn audit_outcome(
    runner: &Runner<'_>,
    active: Option<&str>,
    cached: &Run,
    staged: &Path,
    fresh: &Run,
) -> AuditOutcome {
    let fresh_logs = runner.output.join(&fresh.report.directory);
    if !cache_eligible(fresh, active)
        || !runner
            .node_cache
            .is_some_and(|cache| cache.audit_inputs_current(staged))
        || !fresh.pending_cache.as_ref().is_some_and(|pending| {
            node_inputs::reusable(&fresh_logs.join(node_inputs::JOURNAL), pending.receipt.pid)
        })
    {
        return AuditOutcome::Inconclusive;
    }
    if cached.report.status == fresh.report.status
        && cached.report.exit_code == fresh.report.exit_code
        && same_clean_routes(cached, fresh)
        && cached.recorded.evidence == fresh.recorded.evidence
    {
        AuditOutcome::Matched
    } else {
        AuditOutcome::Mismatch
    }
}

fn publish_audit(
    runner: &Runner<'_>,
    active: Option<&str>,
    plan: &[u8],
    staged: tempfile::TempDir,
    outcome: AuditOutcome,
    report: &mut RunReport,
) -> io::Result<()> {
    let subdirectory = Path::new("cache-audit");
    let archive = runner.output.join(subdirectory);
    match fs::create_dir(&archive) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&archive)?.is_dir() => {}
        Err(error) => return Err(error),
    };
    let cached_directory = subdirectory.join(&report.directory);
    let cached = runner.output.join(&cached_directory);
    fs::rename(staged.path(), &cached)?;
    let quarantined = outcome == AuditOutcome::Mismatch
        && runner.node_cache.is_some_and(|cache| {
            cache
                .quarantine(
                    cache_lane(&report.directory, active),
                    active,
                    plan,
                    &cached,
                    &runner.output.join(&report.directory),
                )
                .is_ok()
        });
    report.cache = Some(CacheStatus::Audited);
    report.cache_audit = Some(CacheAudit {
        outcome,
        cached_directory,
        quarantined,
    });
    Ok(())
}

fn run_node_baselines(
    runner: &Runner<'_>,
    test: TestCommand<'_>,
) -> Result<[Run; 2], Box<dyn Error>> {
    let plans = RunPlans::default();
    let mut audited = None;
    if runner.node_cache.is_some()
        && let Some(plan) = plans.cache_key()
        && let Some((first, first_staged)) = restore_run(runner, "clean", None, &plans, &plan)
        && let Some((repeat, repeat_staged)) =
            restore_run(runner, "clean-repeat", None, &plans, &plan)
        && same_clean_routes(&first, &repeat)
    {
        if runner
            .audit
            .is_some_and(|selection| selection.selects(None))
        {
            audited = Some((plan, [(first, first_staged), (repeat, repeat_staged)]));
        } else {
            let first_destination = runner.output.join("clean");
            if fs::rename(first_staged.path(), &first_destination).is_ok() {
                if fs::rename(repeat_staged.path(), runner.output.join("clean-repeat")).is_ok() {
                    return Ok([first, repeat]);
                }
                // Put the restored copy back in its own staging area before a fresh pair.
                fs::rename(&first_destination, first_staged.path())?;
            }
        }
    }
    let mut pair = [
        execute(runner, test, "clean".into(), None, &plans)?,
        execute(runner, test, "clean-repeat".into(), None, &plans)?,
    ];
    if let Some((plan, cached)) = audited {
        let outcomes = std::array::from_fn::<_, 2, _>(|index| {
            let (run, staged) = &cached[index];
            audit_outcome(runner, None, run, staged.path(), &pair[index])
        });
        for ((fresh, (_, staged)), outcome) in pair.iter_mut().zip(cached).zip(outcomes) {
            if outcome != AuditOutcome::Matched {
                fresh.pending_cache = None;
            }
            publish_audit(runner, None, &plan, staged, outcome, &mut fresh.report)?;
        }
    }
    if baseline_verdict(&pair) == Verdict::Passed && same_clean_routes(&pair[0], &pair[1]) {
        for run in &mut pair {
            store_run(
                runner,
                &run.report.directory,
                None,
                run.pending_cache.take(),
            );
        }
    }
    Ok(pair)
}

fn run_node_mutant(
    runner: &Runner<'_>,
    test: TestCommand<'_>,
    directory: String,
    site: &str,
    plans: &RunPlans,
    clean: &[Run; 2],
) -> Result<MutantReport, Box<dyn Error>> {
    let mut audited = None;
    if runner.node_cache.is_some()
        && let Some(plan) = plans.cache_key()
        && let Some((cached, staged)) = restore_run(runner, &directory, Some(site), plans, &plan)
    {
        if runner
            .audit
            .is_some_and(|selection| selection.selects(Some(site)))
        {
            audited = Some((plan, cached, staged));
        } else if fs::rename(staged.path(), runner.output.join(&directory)).is_ok() {
            return Ok(examine(site.into(), cached, clean));
        }
    }

    let mut fresh = execute(runner, test, directory, Some(site), plans)?;
    let audited = audited.map(|(plan, cached, staged)| {
        let outcome = audit_outcome(runner, Some(site), &cached, staged.path(), &fresh);
        (plan, staged, outcome)
    });
    let mut pending = fresh.pending_cache.take();
    let mut report = examine(site.into(), fresh, clean);
    let reusable = matches!(report.verdict, Verdict::Caught | Verdict::Survived);
    if let Some((plan, staged, outcome)) = audited {
        let outcome = if reusable {
            outcome
        } else {
            AuditOutcome::Inconclusive
        };
        if outcome != AuditOutcome::Matched {
            pending = None;
        }
        publish_audit(runner, Some(site), &plan, staged, outcome, &mut report.run)?;
    }
    if reusable {
        store_run(runner, &report.run.directory, Some(site), pending);
    }
    Ok(report)
}

pub fn run(args: &[String]) -> Result<u8, Box<dyn Error>> {
    let options = Options::parse(args)?;
    fs::create_dir(&options.output)?;
    let output = fs::canonicalize(&options.output)?;
    let node_cache = options
        .node_cache
        .as_ref()
        .zip(options.node_inputs.as_ref())
        .and_then(|(root, preload)| {
            cache::Cache::open(root, options.command, preload.path(), options.timeout).ok()
        });
    let runner = Runner {
        args: &options.command[1..],
        output: &output,
        timeout: options.timeout,
        declared_sites: None,
        law: None,
        node_inputs: options.node_inputs.as_ref(),
        node_cache: node_cache.as_ref(),
        cache_requested: options.node_cache.is_some(),
        audit: options.audit,
    };
    let test = TestCommand {
        executable: Path::new(&options.command[0]),
        directory: None,
    };
    let baseline = Baselines::new(None, run_node_baselines(&runner, test)?);
    let runner = Runner {
        node_cache: runner
            .node_cache
            .filter(|_| same_clean_routes(&baseline.clean[0], &baseline.clean[1])),
        ..runner
    };
    let mut mutants = Vec::new();
    if baseline.verdict == Verdict::Passed {
        for (index, site) in options.sites.into_iter().enumerate() {
            let plans = baseline.plans(site, runner.timeout, None);
            mutants.push(run_node_mutant(
                &runner,
                test,
                format!("mutant-{}", index + 1),
                site,
                &plans,
                &baseline.clean,
            )?);
        }
    }
    baseline.publish(&output, mutants, Vec::new(), true)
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
    let sites = config.sites;
    let mut prepared = prepare_cargo(config, &mut prepare)?;
    if prepared.baseline_exit() == 0 {
        for site in sites {
            let measured = prepared.execute_mutant(site, None, &mut prepare)?;
            prepared.record(measured);
        }
    }
    prepared.finish()
}

struct OwnedCargoRun {
    output: PathBuf,
    original: PathBuf,
    instrumented: PathBuf,
    relative_directory: PathBuf,
    args: Vec<String>,
    sites: Vec<String>,
    declared_sites: String,
    timeout: Duration,
    law: Option<(String, String)>,
}

impl OwnedCargoRun {
    fn invoke(
        &self,
        executable: &Path,
        directory: String,
        active: Option<&str>,
        plans: &RunPlans,
        mut prepare: impl FnMut() -> Result<tempfile::TempDir, Box<dyn Error>>,
    ) -> Result<Run, Box<dyn Error>> {
        let runner = Runner {
            args: &self.args,
            output: &self.output,
            timeout: self.timeout,
            declared_sites: Some(&self.declared_sites),
            law: self.law.as_ref().map(|(id, test)| NamedLaw { id, test }),
            node_inputs: None,
            node_cache: None,
            cache_requested: false,
            audit: None,
        };
        let checkout = prepare()?;
        let working_directory = checkout.path().join(&self.relative_directory);
        let test = TestCommand {
            executable,
            directory: Some(&working_directory),
        };
        execute(&runner, test, directory, active, plans)
    }
}

struct Baselines {
    original: Option<Run>,
    clean: [Run; 2],
    original_check_error: Option<OriginalCheckError>,
    verdict: Verdict,
}

impl Baselines {
    fn new(original: Option<Run>, clean: [Run; 2]) -> Self {
        let original_check_error = original
            .as_ref()
            .and_then(|original| clean.iter().find_map(|run| compare_original(original, run)));
        let verdict = if original_check_error.is_some() {
            Verdict::BaselineFailed
        } else {
            baseline_verdict(&clean)
        };
        Self {
            original,
            clean,
            original_check_error,
            verdict,
        }
    }

    fn plans(
        &self,
        site: &str,
        timeout: Duration,
        owner: Option<(NamedLaw<'_>, u128)>,
    ) -> RunPlans {
        let first = &self.clean[0].recorded.capture;
        let repeat = &self.clean[1].recorded.capture;
        let routes = progress_routes(site, &first.rows, &repeat.rows);
        RunPlans {
            calls: match owner {
                Some((law, maximum)) => test_call_budget(
                    law.id,
                    law.test,
                    site,
                    &first.ordered(),
                    &repeat.ordered(),
                    maximum,
                )
                .map(CallPlan::Test)
                .unwrap_or_default(),
                None => CallPlan::Route(call_budgets(site, &first.rows, &repeat.rows)),
            },
            progress: (!routes.is_empty()).then(|| ProgressPlan {
                active_site: site.to_owned(),
                horizon_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                routes,
            }),
        }
    }

    fn publish(
        self,
        output: &Path,
        mutants: Vec<MutantReport>,
        skipped_sites: Vec<String>,
        print: bool,
    ) -> Result<u8, Box<dyn Error>> {
        let mut verdict = self.verdict;
        if verdict == Verdict::Passed
            && let Some(worst) = mutants.iter().max_by_key(|mutant| mutant.verdict.exit())
            && worst.verdict.exit() > 0
        {
            verdict = worst.verdict;
        }
        let report = Report {
            verdict,
            baseline: self.clean.map(|run| run.report),
            mutants,
            original: self.original.map(|run| run.report),
            original_check_error: self.original_check_error,
            skipped_sites,
        };
        let audit_failed = report
            .baseline
            .iter()
            .chain(report.mutants.iter().map(|mutant| &mutant.run))
            .any(|run| {
                run.cache_audit
                    .as_ref()
                    .is_some_and(|audit| audit.outcome != AuditOutcome::Matched)
            });
        let encoded = serde_json::to_string_pretty(&report)?;
        let mut saved = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join("report.json"))?;
        writeln!(saved, "{encoded}")?;
        if print {
            println!("{encoded}");
        }
        Ok(verdict.exit().max(if audit_failed { 2 } else { 0 }))
    }
}

pub(crate) struct PreparedCargo {
    config: OwnedCargoRun,
    baseline: Baselines,
    launched: BTreeSet<String>,
    mutants: Vec<MutantReport>,
}

pub(crate) fn prepare_cargo(
    config: CargoRun<'_>,
    mut prepare: impl FnMut() -> Result<tempfile::TempDir, Box<dyn Error>>,
) -> Result<PreparedCargo, Box<dyn Error>> {
    if config.law.is_some() && !config.args.is_empty() {
        return Err("named Cargo law tests do not accept adapter arguments".into());
    }
    let config = OwnedCargoRun {
        output: config.output.to_owned(),
        original: config.original.to_owned(),
        instrumented: config.instrumented.to_owned(),
        relative_directory: config.relative_directory.to_owned(),
        args: config.args.to_vec(),
        sites: config.sites.to_vec(),
        declared_sites: config.declared_sites.unwrap_or(config.sites).join("\n"),
        timeout: config
            .timeout
            .unwrap_or(Duration::from_millis(DEFAULT_TIMEOUT_MS)),
        law: config
            .law
            .map(|law| (law.id.to_owned(), law.test.to_owned())),
    };
    let no_plans = RunPlans::default();
    let original = config.invoke(
        &config.original,
        "original".into(),
        None,
        &no_plans,
        &mut prepare,
    )?;
    let baseline = Baselines::new(
        Some(original),
        [
            config.invoke(
                &config.instrumented,
                "clean".into(),
                None,
                &no_plans,
                &mut prepare,
            )?,
            config.invoke(
                &config.instrumented,
                "clean-repeat".into(),
                None,
                &no_plans,
                &mut prepare,
            )?,
        ],
    );
    Ok(PreparedCargo {
        config,
        baseline,
        launched: BTreeSet::new(),
        mutants: Vec::new(),
    })
}

impl PreparedCargo {
    pub(crate) fn baseline_exit(&self) -> u8 {
        self.baseline.verdict.exit()
    }

    pub(crate) fn clean_call_max(&self) -> u128 {
        self.baseline
            .clean
            .iter()
            .filter(|run| terminal_capture(&run.report))
            .map(|run| {
                run.recorded
                    .capture
                    .rows
                    .values()
                    .flat_map(|row| row.sites.values())
                    .map(|count| u128::from(count.evaluations))
                    .sum()
            })
            .max()
            .unwrap_or(0)
    }

    pub(crate) fn execute_mutant(
        &mut self,
        site: &str,
        owner_maximum: Option<u128>,
        prepare: impl FnMut() -> Result<tempfile::TempDir, Box<dyn Error>>,
    ) -> Result<MeasuredMutant, Box<dyn Error>> {
        if self.baseline.verdict != Verdict::Passed {
            return Err("cannot run a mutation against a failing baseline".into());
        }
        if !self.config.sites.iter().any(|assigned| assigned == site)
            || self.launched.contains(site)
        {
            return Err(format!("cannot launch unassigned or repeated mutation {site:?}").into());
        }
        let law = self
            .config
            .law
            .as_ref()
            .map(|(id, test)| NamedLaw { id, test });
        let plans = self
            .baseline
            .plans(site, self.config.timeout, law.zip(owner_maximum));
        let active = self.config.invoke(
            &self.config.instrumented,
            format!("mutant-{}", self.launched.len() + 1),
            Some(site),
            &plans,
            prepare,
        )?;
        self.launched.insert(site.to_owned());
        let test_work_eligible = owner_maximum.is_none()
            || (test_call_baseline(
                &self.baseline.clean[0].recorded.capture.ordered(),
                &self.baseline.clean[1].recorded.capture.ordered(),
            ) == CallBudgetBaseline::Stable
                && !active.recorded.capture.clocked()
                && !active.recorded.capture.unbounded()
                && !matches!(
                    &active.recorded.call_cut,
                    Some(VerifiedCallCut::Unjudged(cut))
                        if cut.reason == UnjudgedCallCutReason::ClockedExecution
                ));
        let counted_work = if test_work_eligible
            && (terminal_capture(&active.report)
                || active.recorded.call_cut.is_some()
                || active.recorded.progress_cut.is_some())
        {
            runtime_route_work(
                site,
                &self.baseline.clean[0].recorded.capture.rows,
                &self.baseline.clean[1].recorded.capture.rows,
                &active.recorded.capture.rows,
            )
        } else {
            Vec::new()
        };
        let infected_work = counted_work.iter().any(|row| {
            active
                .recorded
                .capture
                .rows
                .get(&row.key)
                .and_then(|trace| trace.sites.get(site))
                .is_some_and(|count| count.infections > 0)
        });
        Ok(MeasuredMutant {
            report: examine(site.to_owned(), active, &self.baseline.clean),
            counted_work,
            infected_work,
        })
    }

    pub(crate) fn record(&mut self, measured: MeasuredMutant) {
        self.mutants.push(measured.report);
    }

    pub(crate) fn finish(self) -> Result<u8, Box<dyn Error>> {
        let skipped_sites = if self.baseline.verdict == Verdict::Passed {
            self.config
                .sites
                .into_iter()
                .filter(|site| !self.launched.contains(site))
                .collect()
        } else {
            Vec::new()
        };
        self.baseline.publish(
            &self.config.output,
            self.mutants,
            skipped_sites,
            self.config.law.is_none(),
        )
    }
}

fn terminal_capture(report: &RunReport) -> bool {
    report.capture_error.is_none() && (report.passed() || report.behavior_failed())
}

pub(crate) struct MeasuredMutant {
    report: MutantReport,
    counted_work: Vec<RuntimeRouteWork>,
    infected_work: bool,
}

impl MeasuredMutant {
    pub(crate) fn outcome(&self) -> Verdict {
        self.report.verdict
    }

    pub(crate) fn is_credited_call_cut(&self) -> bool {
        self.report.call_cut.is_some()
    }

    pub(crate) fn is_unjudged_call_cut(&self) -> bool {
        self.report.unjudged_call_cut.is_some()
    }

    pub(crate) fn is_progress_cut(&self) -> bool {
        self.report.progress_cut.is_some()
    }

    pub(crate) fn is_behavior_catch(&self) -> bool {
        self.report.verdict == Verdict::Caught && !self.report.evidence.is_empty()
    }

    pub(crate) fn counted_work(&self) -> &[RuntimeRouteWork] {
        &self.counted_work
    }

    pub(crate) fn infected_work(&self) -> bool {
        self.infected_work
    }

    pub(crate) fn discard_ordinary_verdict(&mut self) {
        self.report.verdict = Verdict::Superseded;
        self.report.diagnostic = None;
        self.report.evidence.clear();
        self.report.work_evidence.clear();
        self.report.call_cut = None;
        self.report.clocked_call_cut = false;
        self.report.unjudged_call_cut = None;
        self.report.progress_cut = None;
    }

    pub(crate) fn mark_aggregate_cut(&mut self, limit: u128, reached: u128) {
        self.discard_ordinary_verdict();
        self.report.verdict = Verdict::Caught;
        self.report.aggregate_cut = Some(AggregateCut {
            limit,
            reached,
            routes: self.counted_work.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use serde_json::{Value, json};
    use tenkei::{
        evidence::{EvidenceKind, LawEvidence, ObservationEvidence},
        mutation::{CallBudget, MutationSwitch},
        registry::HistoryRoute,
    };

    use super::*;

    #[test]
    fn cache_audit_sampling_is_seeded_by_site() {
        let sites = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let selected = |seed| {
            let selection = AuditSelection { percent: 25, seed };
            sites
                .into_iter()
                .filter(|site| selection.selects(Some(site)))
                .collect::<Vec<_>>()
        };
        assert_eq!(selected(3), ["c", "g"]);
        assert_eq!(selected(7), ["a", "i", "j"]);
        let all = AuditSelection {
            percent: 100,
            seed: u64::MAX,
        };
        assert!(all.selects(None));
        assert!(sites.into_iter().all(|site| all.selects(Some(site))));
    }

    #[test]
    fn cache_audit_flags_require_cache_and_valid_selection() {
        let directory = tempfile::tempdir().unwrap();
        let preload = directory.path().join("preload.ts");
        fs::write(&preload, "").unwrap();
        let preload = preload.to_str().unwrap();
        let args = |extras: &[&str]| {
            ["--site", "site", "--output", "out"]
                .into_iter()
                .chain(extras.iter().copied())
                .chain(["--", "node"])
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        for extras in [
            vec!["--audit-reuse"],
            vec![
                "--node-inputs",
                preload,
                "--node-cache",
                "cache",
                "--audit-sample",
                "0",
            ],
            vec![
                "--node-inputs",
                preload,
                "--node-cache",
                "cache",
                "--audit-sample",
                "101",
            ],
            vec![
                "--node-inputs",
                preload,
                "--node-cache",
                "cache",
                "--audit-reuse",
                "--audit-sample",
                "1",
            ],
            vec![
                "--node-inputs",
                preload,
                "--node-cache",
                "cache",
                "--audit-reuse",
                "--audit-seed",
                "1",
            ],
        ] {
            assert!(Options::parse(&args(&extras)).is_err(), "{extras:?}");
        }
        let arguments = args(&[
            "--node-inputs",
            preload,
            "--node-cache",
            "cache",
            "--audit-seed",
            "7",
            "--audit-sample",
            "25",
        ]);
        let selection = Options::parse(&arguments).unwrap().audit.unwrap();
        assert_eq!((selection.percent, selection.seed), (25, 7));
    }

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
        if mode == "clocked-no-test-grant" {
            for (name, clocked) in [("deterministic", false), ("clocked", true)] {
                let key = ObservationRoute {
                    law: "named".into(),
                    test: NAMED_TEST.into(),
                    route: HistoryRoute::Constructed { name: name.into() },
                };
                let mut switch = MutationSwitch::from_environment().unwrap();
                switch.enable_call_budget(key.clone(), None).unwrap();
                assert!(switch.choose("unscheduled", true, false));
                let mut row =
                    switch.evidence(ObservationEvidence::new(key, &[json!(true)]).unwrap());
                row.clocked = clocked;
                row.append_to_capture().unwrap();
            }
            return;
        }
        let mut switch = MutationSwitch::from_environment().unwrap();
        let route = HistoryRoute::Constructed {
            name: "fixed".into(),
        };
        let mut key = ObservationRoute {
            law: "named".into(),
            test: NAMED_TEST.into(),
            route: route.clone(),
        };
        if mode == "aggregate" {
            let budget = env::var_os(CALL_BUDGET_ENV).map(|path| {
                let mut budgets: Vec<CallBudget> =
                    serde_json::from_reader(File::open(path).unwrap()).unwrap();
                assert_eq!(budgets.len(), 1);
                budgets.pop().unwrap()
            });
            switch.enable_call_budget(key.clone(), budget).unwrap();
        }
        let value = switch.choose("comparison", true, false);
        if !value && mode == "wrong-trace" {
            key.law = "other".into();
        }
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

    #[test]
    fn phased_cargo_can_replace_an_ordinary_catch_and_report_unrun_sites() {
        let scratch = tempfile::tempdir().unwrap();
        let binary = env::current_exe().unwrap();
        for mark_cut in [false, true] {
            let output = scratch.path().join(mark_cut.to_string());
            fs::create_dir(&output).unwrap();
            let checkout = || {
                let checkout = tempfile::tempdir_in(scratch.path())?;
                fs::write(checkout.path().join("named-fixture.txt"), "aggregate")?;
                Ok(checkout)
            };
            let mut prepared = prepare_cargo(
                CargoRun {
                    output: &output,
                    original: &binary,
                    instrumented: &binary,
                    relative_directory: Path::new(""),
                    args: &[],
                    sites: &["comparison".into(), "unscheduled".into()],
                    declared_sites: None,
                    timeout: None,
                    law: Some(NamedLaw {
                        id: "named",
                        test: NAMED_TEST,
                    }),
                },
                checkout,
            )
            .unwrap();
            assert_eq!(prepared.baseline_exit(), 0);
            assert_eq!(prepared.clean_call_max(), 1);
            let mut measured = prepared
                .execute_mutant("comparison", None, checkout)
                .unwrap();
            assert_eq!(measured.outcome(), Verdict::Caught);
            assert!(!measured.is_credited_call_cut());
            assert!(!measured.is_unjudged_call_cut());
            assert!(measured.infected_work());
            assert_eq!(measured.counted_work()[0].calls, 1);
            if mark_cut {
                measured.mark_aggregate_cut(100_000, 100_001);
            } else {
                measured.discard_ordinary_verdict();
            }
            prepared.record(measured);
            assert_eq!(prepared.finish().unwrap(), 0);
            let report: Value =
                serde_json::from_reader(File::open(output.join("report.json")).unwrap()).unwrap();
            assert_eq!(report["skipped_sites"], json!(["unscheduled"]));
            assert_eq!(report["verdict"], "passed");
            let mutant = &report["mutants"][0];
            assert!(mutant.get("evidence").is_none());
            if mark_cut {
                assert_eq!(mutant["verdict"], "caught");
                assert_eq!(mutant["aggregate_cut"]["limit"], 100_000);
                assert_eq!(mutant["aggregate_cut"]["reached"], 100_001);
                assert_eq!(mutant["aggregate_cut"]["routes"][0]["calls"], 1);
            } else {
                assert_eq!(mutant["verdict"], "superseded");
                assert!(mutant.get("aggregate_cut").is_none());
            }
        }
    }

    #[test]
    fn clocked_test_cannot_supply_aggregate_work_without_a_live_grant() {
        let scratch = tempfile::tempdir().unwrap();
        let output = scratch.path().join("output");
        fs::create_dir(&output).unwrap();
        let binary = env::current_exe().unwrap();
        let checkout = || {
            let checkout = tempfile::tempdir_in(scratch.path())?;
            fs::write(
                checkout.path().join("named-fixture.txt"),
                "clocked-no-test-grant",
            )?;
            Ok(checkout)
        };
        let mut prepared = prepare_cargo(
            CargoRun {
                output: &output,
                original: &binary,
                instrumented: &binary,
                relative_directory: Path::new(""),
                args: &[],
                sites: &["comparison".into()],
                declared_sites: Some(&["comparison".into(), "unscheduled".into()]),
                timeout: None,
                law: Some(NamedLaw {
                    id: "named",
                    test: NAMED_TEST,
                }),
            },
            checkout,
        )
        .unwrap();
        assert_eq!(prepared.baseline_exit(), 0);
        let mutant = prepared
            .execute_mutant("comparison", Some(2), checkout)
            .unwrap();
        assert_eq!(mutant.outcome(), Verdict::Survived);
        assert!(!output.join("mutant-1").join(CALL_PLAN).exists());
        assert!(mutant.counted_work().is_empty());
    }

    #[test]
    fn a_test_cut_cannot_claim_infections_beyond_the_completed_prefix() {
        let key = ObservationRoute {
            law: "test.law".into(),
            test: "test::case".into(),
            route: HistoryRoute::Constructed {
                name: "completed".into(),
            },
        };
        let mut switch = MutationSwitch::new(Some("choice".into()));
        switch.enable_call_budget(key.clone(), None).unwrap();
        for _ in 0..3 {
            assert!(switch.choose("other", true, true));
        }
        let row = switch.evidence(ObservationEvidence::new(key.clone(), &[json!(true)]).unwrap());
        let capture = CapturedRoutes {
            rows: BTreeMap::from([(key.clone(), row)]),
            order: vec![key.clone()],
        };
        let mut cut = CallCut {
            key: ObservationRoute {
                route: HistoryRoute::Constructed {
                    name: "pending".into(),
                },
                ..key
            },
            active_site: "choice".into(),
            limit: 3,
            evaluations: 4,
            selected_infections: 1,
        };
        assert!(!capture.supports_test_cut(&cut));
        cut.selected_infections = 0;
        assert!(capture.supports_test_cut(&cut));
        cut.limit += 1;
        cut.evaluations += 1;
        cut.selected_infections = 1;
        assert!(capture.supports_test_cut(&cut));
        cut.selected_infections = 2;
        assert!(!capture.supports_test_cut(&cut));
    }

    #[test]
    fn a_test_cut_after_an_unbounded_sibling_stays_physical_only() {
        let key = ObservationRoute {
            law: "test.law".into(),
            test: "test::case".into(),
            route: HistoryRoute::Constructed {
                name: "completed".into(),
            },
        };
        let switch = MutationSwitch::new(Some("choice".into()));
        let row = switch.evidence(ObservationEvidence::new(key.clone(), &[json!(true)]).unwrap());
        let capture = CapturedRoutes {
            rows: BTreeMap::from([(key.clone(), row)]),
            order: vec![key.clone()],
        };
        let grant = tenkei::mutation::TestCallBudget {
            law: key.law.clone(),
            test: key.test.clone(),
            active_site: "choice".into(),
            limit: 3,
            baseline: CallBudgetBaseline::Stable,
        };
        let cut = CallCut {
            key: ObservationRoute {
                route: HistoryRoute::Constructed {
                    name: "pending".into(),
                },
                ..key
            },
            active_site: "choice".into(),
            limit: 3,
            evaluations: 4,
            selected_infections: 1,
        };
        let receipt = ProcessCallCut {
            pid: std::process::id(),
            cut,
            clocked: false,
        };
        assert_eq!(
            capture.judge_call_cut(&receipt, &CallPlan::Test(grant)),
            Some(CallCutJudgment::Unjudged(
                UnjudgedCallCutReason::UnboundedExecution
            ))
        );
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
            if mode == "unstable-baseline"
                && Path::new(&env::var_os(RUNTIME_CAPTURE_ENV).unwrap())
                    .parent()
                    .unwrap()
                    .ends_with("clean-repeat")
            {
                for _ in 0..1000 {
                    switch.choose("unscheduled", true, true);
                }
            }
            let mut evidence =
                switch.evidence(ObservationEvidence::new(key, &[json!(value)]).unwrap());
            evidence.clocked = mode == "clocked-baseline";
            evidence.append_to_capture().unwrap();
            assert!(env::var_os(CALL_CUT_ENV).is_none());
            return;
        }
        let budget = budget.unwrap();
        if matches!(
            mode.as_str(),
            "actual" | "clocked-baseline" | "unstable-baseline"
        ) {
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
            clocked: matches!(mode.as_str(), "clocked" | "wrong-process"),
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
            ("clocked", 1, "survived"),
            ("clocked-baseline", 1, "survived"),
            ("unstable-baseline", 1, "survived"),
            ("absent", 2, "unattributed_failure"),
            ("wrong-route", 2, "unattributed_failure"),
            ("wrong-process", 2, "unattributed_failure"),
            ("noninfecting", 1, "survived"),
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
            assert_eq!(
                mutant.get("clocked_call_cut"),
                matches!(mode, "clocked" | "clocked-baseline").then_some(&Value::Bool(true)),
            );
            let unjudged = mutant.get("unjudged_call_cut");
            let expected = match mode {
                "clocked" => Some(("clocked_execution", 100_000, 1)),
                "clocked-baseline" => Some(("clocked_baseline", 100_000, 1)),
                "unstable-baseline" => Some(("unstable_baseline", 100_100, 1)),
                "noninfecting" => Some(("uninfected_execution", 100_000, 0)),
                _ => None,
            };
            if let Some((reason, limit, infections)) = expected {
                let unjudged = unjudged.unwrap();
                assert_eq!(unjudged["reason"], reason);
                assert_eq!(unjudged["cut"]["limit"], limit);
                assert_eq!(unjudged["cut"]["evaluations"], limit + 1);
                assert_eq!(unjudged["cut"]["selected_infections"], infections);
            } else {
                assert!(unjudged.is_none());
            }
        }
    }

    const PROGRESS_TEST: &str = "runtime_gap::tests::progress_cut_fixture";

    #[test]
    fn progress_cut_fixture() {
        let Ok(mode) = fs::read_to_string("progress-cut-fixture.txt") else {
            return;
        };
        let mut key = ObservationRoute {
            law: "progress".into(),
            test: PROGRESS_TEST.into(),
            route: HistoryRoute::Constructed {
                name: "fixed".into(),
            },
        };
        let mut switch = MutationSwitch::from_environment().unwrap();
        let observed = switch.choose("comparison", true, false);
        if observed || mode == "contradictory" {
            let mut evidence =
                switch.evidence(ObservationEvidence::new(key.clone(), &[json!(observed)]).unwrap());
            evidence.progress_tracking = mode != "not-opted-in";
            evidence.append_to_capture().unwrap();
        }
        if observed {
            assert!(env::var_os(PROGRESS_PLAN_ENV).is_none());
            assert!(env::var_os(PROGRESS_CUT_ENV).is_none());
            return;
        }
        if mode == "witness" {
            println!(
                "{}",
                RoutedLawEvidence {
                    test: key.test.clone(),
                    route: key.route.clone(),
                    kind: EvidenceKind::Behavior,
                    witness: LawEvidence {
                        law: key.law.clone(),
                        checkpoint: "result".into(),
                        path: "/status".into(),
                    },
                }
            );
        }
        if mode != "not-opted-in" {
            let plan: ProgressPlan = serde_json::from_reader(
                File::open(env::var_os(PROGRESS_PLAN_ENV).unwrap()).unwrap(),
            )
            .unwrap();
            assert_eq!(plan.routes, std::slice::from_ref(&key));
            assert_eq!(plan.active_site, "comparison");
            assert_eq!(plan.horizon_ms, if mode == "timeout" { 500 } else { 5000 });
            if mode == "naked" {
                std::process::exit(i32::from(PROGRESS_CUT_EXIT_CODE));
            }
            if mode == "wrong-route" {
                key.route = HistoryRoute::Constructed {
                    name: "unrelated".into(),
                };
            }
            let mut receipt = File::create_new(env::var_os(PROGRESS_CUT_ENV).unwrap()).unwrap();
            if mode == "malformed" {
                receipt.write_all(b"{}\n").unwrap();
            } else {
                let record = ProcessProgressCut {
                    pid: std::process::id() + u32::from(mode == "wrong-process"),
                    cut: ProgressCut {
                        key,
                        active_site: plan.active_site,
                        idle_ms: 500,
                        selected_infections: 1,
                    },
                };
                writeln!(receipt, "{}", serde_json::to_string(&record).unwrap()).unwrap();
            }
        } else {
            assert!(env::var_os(PROGRESS_PLAN_ENV).is_none());
            assert!(env::var_os(PROGRESS_CUT_ENV).is_none());
        }
        if mode == "timeout" {
            std::thread::sleep(Duration::from_secs(30));
        }
        std::process::exit(i32::from(PROGRESS_CUT_EXIT_CODE));
    }

    #[test]
    fn named_cargo_requires_a_matching_progress_receipt_on_a_pending_opted_in_route() {
        let scratch = tempfile::tempdir().unwrap();
        let binary = env::current_exe().unwrap();
        for (mode, exit, verdict) in [
            ("receipt", 0, "caught"),
            ("not-opted-in", 2, "unattributed_failure"),
            ("naked", 2, "unattributed_failure"),
            ("wrong-route", 2, "unattributed_failure"),
            ("wrong-process", 2, "unattributed_failure"),
            ("contradictory", 2, "unattributed_failure"),
            ("witness", 2, "unattributed_failure"),
            ("malformed", 2, "invalid_capture"),
            ("timeout", 3, "timeout"),
        ] {
            let output = scratch.path().join(mode);
            fs::create_dir(&output).unwrap();
            let config = CargoRun {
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
                    id: "progress",
                    test: PROGRESS_TEST,
                }),
            };
            let checkout = || {
                let checkout = tempfile::tempdir_in(scratch.path())?;
                fs::write(checkout.path().join("progress-cut-fixture.txt"), mode)?;
                Ok(checkout)
            };
            let mut run = prepare_cargo(config, checkout).unwrap();
            let mutation = run.execute_mutant("comparison", None, checkout).unwrap();
            assert_eq!(mutation.is_progress_cut(), mode == "receipt", "{mode}");
            run.record(mutation);
            assert_eq!(run.finish().unwrap(), exit, "{mode}");
            let report: Value =
                serde_json::from_reader(File::open(output.join("report.json")).unwrap()).unwrap();
            let mutant = &report["mutants"][0];
            assert_eq!(mutant["verdict"], verdict, "{mode}: {report}");
            assert!(!output.join("clean").join(PROGRESS_PLAN).exists());
            assert!(!output.join("mutant-1").join(CALL_PLAN).exists());
            if mode == "receipt" {
                assert_eq!(mutant["progress_cut"]["idle_ms"], 500);
            } else {
                assert!(mutant.get("progress_cut").is_none());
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
