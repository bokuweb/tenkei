//! Run Quint tests, simulations, and bounded model checks.

use std::{
    error::Error,
    ffi::OsStr,
    fmt, fs, io,
    io::{Read, Seek},
    path::{Component, Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::Duration,
};

use serde::Deserialize;
use serde_json::Value;

use crate::{Step, process, read_trace};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug)]
pub enum QuintError {
    InvalidIdentifier,
    InvalidSpecPath,
    InvalidActions,
    InvalidSimulation,
    InvalidVerification,
    InvalidTimeout,
    Io(io::Error),
    Evaluation {
        code: Option<i32>,
        diagnostic: String,
    },
    Verification {
        code: Option<i32>,
        diagnostic: String,
    },
    TimedOut {
        limit: Duration,
        diagnostic: String,
    },
    MissingTrace,
    InvalidTrace(serde_json::Error),
}

impl fmt::Display for QuintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier => formatter.write_str("expected Quint names as identifiers"),
            Self::InvalidSpecPath => {
                formatter.write_str("expected a relative Quint import of a .qnt file")
            }
            Self::InvalidActions => formatter
                .write_str("expected one initial Quint action and nonblank continuation actions"),
            Self::InvalidSimulation => formatter
                .write_str("expected positive simulation bounds, with traces at most max_samples"),
            Self::InvalidVerification => {
                formatter.write_str("expected a positive, safe Quint verification step bound")
            }
            Self::InvalidTimeout => formatter.write_str("Quint timeout must be positive"),
            Self::Io(error) => write!(formatter, "Quint I/O failed: {error}"),
            Self::Evaluation { code, diagnostic } => {
                write!(formatter, "Quint test failed ({code:?}): {diagnostic}")
            }
            Self::Verification { code, diagnostic } => {
                write!(
                    formatter,
                    "Quint verification failed ({code:?}): {diagnostic}"
                )
            }
            Self::TimedOut { limit, diagnostic } if diagnostic.is_empty() => {
                write!(formatter, "Quint exceeded its {limit:?} deadline")
            }
            Self::TimedOut { limit, diagnostic } => {
                write!(
                    formatter,
                    "Quint exceeded its {limit:?} deadline: {diagnostic}"
                )
            }
            Self::MissingTrace => formatter.write_str("Quint did not emit an ITF trace"),
            Self::InvalidTrace(error) => write!(formatter, "Quint returned invalid ITF: {error}"),
        }
    }
}

impl Error for QuintError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidTrace(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for QuintError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Select the executable and an optional wall-clock deadline for each invocation.
pub struct Runner<'a> {
    pub executable: &'a OsStr,
    pub timeout: Option<Duration>,
}

impl Default for Runner<'_> {
    fn default() -> Self {
        Self {
            executable: OsStr::new("quint"),
            timeout: None,
        }
    }
}

/// Evaluate one test with a fixed seed. Source is trusted, self-contained Quint code.
pub fn run_test(source: &str, module: &str, test: &str) -> Result<Vec<Step>, QuintError> {
    Runner::default().run_test(source, module, test)
}

/// Evaluate a named test in a Quint file, resolving its imports in its source directory.
pub fn run_test_file(spec: &Path, module: &str, test: &str) -> Result<Vec<Step>, QuintError> {
    Runner::default().run_test_file(spec, module, test)
}

/// Evaluate exact trusted action expressions against a Quint file and its imports.
pub fn run_actions(spec: &Path, module: &str, actions: &[String]) -> Result<Vec<Step>, QuintError> {
    Runner::default().run_actions(spec, module, actions)
}

const REPLAY_MODULE: &str = "TenkeiCommandReplay";
const REPLAY_TEST: &str = "replayCandidateTest";

impl Runner<'_> {
    pub fn run_test(
        &self,
        source: &str,
        module: &str,
        test: &str,
    ) -> Result<Vec<Step>, QuintError> {
        validate_names(module, test)?;
        let directory = tempfile::tempdir()?;
        let spec = directory.path().join("tenkei.qnt");
        fs::write(&spec, source)?;
        self.evaluate_test(
            &spec,
            module,
            test,
            &directory.path().join("history.itf.json"),
        )
    }

    pub fn run_test_file(
        &self,
        spec: &Path,
        module: &str,
        test: &str,
    ) -> Result<Vec<Step>, QuintError> {
        validate_names(module, test)?;
        let directory = tempfile::tempdir()?;
        self.evaluate_test(
            &std::path::absolute(spec)?,
            module,
            test,
            &directory.path().join("history.itf.json"),
        )
    }

    pub fn run_actions(
        &self,
        spec: &Path,
        module: &str,
        actions: &[String],
    ) -> Result<Vec<Step>, QuintError> {
        if !is_identifier(module) || module == REPLAY_MODULE {
            return Err(QuintError::InvalidIdentifier);
        }
        let (initial, subsequent) = actions.split_first().ok_or(QuintError::InvalidActions)?;
        if actions.iter().any(|action| action.trim().is_empty()) {
            return Err(QuintError::InvalidActions);
        }

        let directory = tempfile::tempdir()?;
        let folder = directory.path().canonicalize()?;
        let imported = import_path(&folder, spec)?;
        let mut source = format!(
            "module {REPLAY_MODULE} {{\n  import {module}.* from \"{imported}\"\n  run {REPLAY_TEST} = ({initial})"
        );
        for action in subsequent {
            source.push_str(&format!("\n    .then({action})"));
        }
        source.push_str("\n}\n");
        let spec = folder.join("candidate.qnt");
        fs::write(&spec, source)?;
        self.evaluate_test(
            &spec,
            REPLAY_MODULE,
            REPLAY_TEST,
            &folder.join("history.itf.json"),
        )
    }
}

fn import_path(directory: &Path, spec: &Path) -> Result<String, QuintError> {
    if spec.extension().is_none_or(|extension| extension != "qnt") {
        return Err(QuintError::InvalidSpecPath);
    }
    let resolved = std::path::absolute(spec)?;
    if !resolved.is_file()
        || resolved
            .extension()
            .is_none_or(|extension| extension != "qnt")
    {
        return Err(QuintError::InvalidSpecPath);
    }
    let resolved = resolved.with_extension("");
    let mut base = directory.components().peekable();
    let mut target = resolved.components().peekable();
    while base.peek().is_some() && base.peek() == target.peek() {
        base.next();
        target.next();
    }
    if base
        .clone()
        .chain(target.clone())
        .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
    {
        return Err(QuintError::InvalidSpecPath);
    }
    let mut relative = PathBuf::new();
    relative.extend(base.map(|_| ".."));
    relative.extend(target);
    let import = relative.to_str().ok_or(QuintError::InvalidSpecPath)?;
    if import.contains(['"', '\r', '\n']) {
        return Err(QuintError::InvalidSpecPath);
    }
    Ok(import.replace(std::path::MAIN_SEPARATOR, "/"))
}

fn validate_names(module: &str, test: &str) -> Result<(), QuintError> {
    if !is_identifier(module) || !is_identifier(test) {
        return Err(QuintError::InvalidIdentifier);
    }
    Ok(())
}

/// Generate bounded, seeded ITF histories using Quint's model-based testing mode.
pub struct Simulation<'a> {
    pub main: Option<&'a str>,
    pub init: Option<&'a str>,
    pub step: Option<&'a str>,
    pub invariant: Option<&'a str>,
    pub seed: u64,
    pub max_samples: usize,
    pub max_steps: usize,
    pub traces: usize,
}

pub fn simulate(spec: &Path, simulation: Simulation<'_>) -> Result<Vec<Vec<Step>>, QuintError> {
    Runner::default().simulate(spec, simulation)
}

impl Runner<'_> {
    pub fn simulate(
        &self,
        spec: &Path,
        simulation: Simulation<'_>,
    ) -> Result<Vec<Vec<Step>>, QuintError> {
        if simulation.traces == 0
            || simulation.traces > simulation.max_samples
            || simulation.max_samples as u64 > MAX_SAFE_INTEGER
            || simulation.max_steps == 0
            || simulation.max_steps as u64 > MAX_SAFE_INTEGER
        {
            return Err(QuintError::InvalidSimulation);
        }
        let selectors = [
            ("main", simulation.main),
            ("init", simulation.init),
            ("step", simulation.step),
            ("invariant", simulation.invariant),
        ];
        if selectors
            .iter()
            .any(|(_, selection)| selection.is_some_and(|name| !is_identifier(name)))
        {
            return Err(QuintError::InvalidIdentifier);
        }

        let spec = std::path::absolute(spec)?;
        let directory = tempfile::tempdir()?;
        let trace = directory.path().join("history{seq}.itf.json");
        let mut command = Command::new(self.executable);
        command
            .arg("run")
            .arg(spec)
            .args([
                "--mbt".to_owned(),
                "--verbosity=1".to_owned(),
                format!("--seed={}", simulation.seed),
                format!("--max-samples={}", simulation.max_samples),
                format!("--max-steps={}", simulation.max_steps),
                format!("--n-traces={}", simulation.traces),
            ])
            .arg("--out-itf")
            .arg(&trace);
        for (option, selection) in selectors {
            if let Some(name) = selection {
                command.arg(format!("--{option}={name}"));
            }
        }
        self.execute(&mut command)?;

        let mut traces = Vec::new();
        for entry in fs::read_dir(directory.path())? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(index) = name
                .to_str()
                .and_then(|name| name.strip_prefix("history"))
                .and_then(|name| name.strip_suffix(".itf.json"))
            else {
                continue;
            };
            let Ok(index) = index.parse::<usize>() else {
                continue;
            };
            traces.push((index, entry.path()));
        }
        if traces.is_empty() {
            return Err(QuintError::MissingTrace);
        }
        traces.sort_unstable();
        traces.iter().map(|(_, path)| load_trace(path)).collect()
    }

    fn evaluate_test(
        &self,
        spec: &Path,
        module: &str,
        test: &str,
        trace: &Path,
    ) -> Result<Vec<Step>, QuintError> {
        let mut command = Command::new(self.executable);
        command
            .arg("test")
            .arg(spec)
            .args([
                format!("--main={module}"),
                format!("--match=^{test}$"),
                "--seed=1".into(),
                "--max-samples=1".into(),
            ])
            .arg("--out-itf")
            .arg(trace);
        self.execute(&mut command)?;
        load_trace(trace)
    }

    fn execute(&self, command: &mut Command) -> Result<(), QuintError> {
        let (status, diagnostic) = self.invoke(command)?;
        if status.success() {
            Ok(())
        } else {
            Err(QuintError::Evaluation {
                code: status.code(),
                diagnostic,
            })
        }
    }

    fn invoke(&self, command: &mut Command) -> Result<(ExitStatus, String), QuintError> {
        let Some(limit) = self.timeout else {
            let output = command.output()?;
            return Ok((output.status, diagnostic(&output.stderr, &output.stdout)));
        };
        if limit.is_zero() {
            return Err(QuintError::InvalidTimeout);
        }
        let stdout = tempfile::tempfile()?;
        let stderr = tempfile::tempfile()?;
        command
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?);
        let result = process::run(command, Some(limit))?;
        match result {
            process::Completion::Exited(status) => {
                Ok((status, diagnostic(&tail(stderr)?, &tail(stdout)?)))
            }
            process::Completion::TimedOut => Err(QuintError::TimedOut {
                limit,
                diagnostic: diagnostic(&tail(stderr)?, &tail(stdout)?),
            }),
        }
    }
}

/// Select the invariant and transition bound for an Apalache model check.
pub struct Verification<'a> {
    pub main: Option<&'a str>,
    pub init: Option<&'a str>,
    pub step: Option<&'a str>,
    pub invariant: &'a str,
    pub max_steps: usize,
}

#[derive(Debug)]
pub enum VerificationOutcome {
    /// No violation was found within the step bound.
    Verified,
    /// Apalache reported an issue such as an invariant violation or a deadlock.
    Violated {
        counterexample: Option<Counterexample>,
    },
}

/// Raw model checker ITF, which can be projected when replay variables are present.
#[derive(Debug)]
pub struct Counterexample {
    pub itf: Value,
}

impl Counterexample {
    /// Project counterexamples from models that expose `command` and `observation`.
    pub fn project(&self) -> Result<Vec<Step>, QuintError> {
        self.project_with_unit_paths(&[])
    }

    /// Decode Apalache units at model-declared JSON Pointers relative to each state.
    ///
    /// Apalache encodes a unit and the record `{tag: "UNIT"}` identically.
    /// Pass only positions the model reserves for units or other noncolliding values.
    pub fn project_with_unit_paths(&self, unit_paths: &[&str]) -> Result<Vec<Step>, QuintError> {
        let mut trace = self.itf.clone();
        if let Some(meta) = trace.get_mut("#meta").and_then(Value::as_object_mut) {
            // Apalache emits ITF with no execution status.
            meta.entry("status").or_insert_with(|| Value::from("ok"));
        }
        if let Some(states) = trace.get_mut("states").and_then(Value::as_array_mut) {
            let encoded_unit = serde_json::json!({"tag": "UNIT"});
            let empty_tuple = serde_json::json!({"#tup": []});
            for state in states {
                for path in unit_paths {
                    if let Some(value) = state
                        .pointer_mut(path)
                        .filter(|value| **value == encoded_unit)
                    {
                        *value = empty_tuple.clone();
                    }
                }
            }
        }
        read_trace(&trace.to_string()).map_err(QuintError::InvalidTrace)
    }
}

#[derive(Deserialize)]
struct VerificationResult {
    stage: String,
    status: Option<String>,
    #[serde(default)]
    errors: Vec<VerificationDiagnostic>,
}

#[derive(Deserialize)]
struct VerificationDiagnostic {
    explanation: String,
}

impl Runner<'_> {
    /// Check a Quint invariant with Apalache using the installed Quint CLI.
    pub fn verify(
        &self,
        spec: &Path,
        verification: Verification<'_>,
    ) -> Result<VerificationOutcome, QuintError> {
        if verification.max_steps == 0 || verification.max_steps as u64 > MAX_SAFE_INTEGER {
            return Err(QuintError::InvalidVerification);
        }
        let selectors = [
            ("main", verification.main),
            ("init", verification.init),
            ("step", verification.step),
            ("invariant", Some(verification.invariant)),
        ];
        if selectors
            .iter()
            .any(|(_, selection)| selection.is_some_and(|name| !is_identifier(name)))
        {
            return Err(QuintError::InvalidIdentifier);
        }

        let spec = std::path::absolute(spec)?;
        let directory = tempfile::tempdir()?;
        let result_path = directory.path().join("result.json");
        let trace_path = directory.path().join("counterexample.itf.json");
        let executable = Path::new(self.executable);
        let executable = if executable.file_name() == Some(self.executable) {
            executable.to_owned()
        } else {
            std::path::absolute(executable)?
        };
        let mut command = Command::new(executable);
        command
            .current_dir(directory.path())
            .arg("verify")
            .arg(spec)
            .args(["--backend=apalache", "--verbosity=0"])
            .arg(format!("--max-steps={}", verification.max_steps))
            .arg("--out")
            .arg(&result_path)
            .arg("--out-itf")
            .arg(&trace_path);
        for (option, selection) in selectors {
            if let Some(name) = selection {
                command.arg(format!("--{option}={name}"));
            }
        }

        let (exit, output) = self.invoke(&mut command)?;
        let verification_error = |details: &str| QuintError::Verification {
            code: exit.code(),
            diagnostic: [details, &output]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let result: VerificationResult =
            serde_json::from_reader(fs::File::open(result_path).map_err(|error| {
                verification_error(&format!("cannot read Quint result: {error}"))
            })?)
            .map_err(|error| verification_error(&format!("invalid Quint result: {error}")))?;
        match (result.stage.as_str(), result.status.as_deref(), exit.code()) {
            ("verifying", Some("ok"), Some(0)) => Ok(VerificationOutcome::Verified),
            ("verifying", Some("violation"), Some(1)) => {
                let counterexample = match fs::File::open(trace_path) {
                    Ok(file) => Some(Counterexample {
                        itf: serde_json::from_reader(file).map_err(QuintError::InvalidTrace)?,
                    }),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                Ok(VerificationOutcome::Violated { counterexample })
            }
            _ => {
                let errors = result
                    .errors
                    .into_iter()
                    .map(|error| error.explanation)
                    .collect::<Vec<_>>();
                let mut message = format!("stage {:?}, status {:?}", result.stage, result.status);
                for error in errors {
                    message.push('\n');
                    message.push_str(&error);
                }
                Err(verification_error(&message))
            }
        }
    }
}

fn tail(mut output: fs::File) -> io::Result<Vec<u8>> {
    const DIAGNOSTIC_LIMIT: u64 = 64 * 1024;
    let length = output.metadata()?.len();
    output.seek(io::SeekFrom::Start(length.saturating_sub(DIAGNOSTIC_LIMIT)))?;
    let mut bytes = Vec::new();
    output.take(DIAGNOSTIC_LIMIT).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn diagnostic(stderr: &[u8], stdout: &[u8]) -> String {
    [stderr, stdout]
        .into_iter()
        .map(String::from_utf8_lossy)
        .filter(|text| !text.trim().is_empty())
        .map(|text| text.trim().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn load_trace(trace: &Path) -> Result<Vec<Step>, QuintError> {
    let contents = match fs::read_to_string(trace) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(QuintError::MissingTrace);
        }
        Err(error) => return Err(error.into()),
    };
    read_trace(&contents).map_err(QuintError::InvalidTrace)
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.bytes();
    chars
        .next()
        .is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && chars.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}
