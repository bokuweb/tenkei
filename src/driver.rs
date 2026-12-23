use std::{
    error::Error,
    fs::{self, File},
    io::{self, ErrorKind, Read},
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

use crate::{
    collect::{TestBinary, checked, test_binary, test_build},
    view,
};
use serde_json::Value;
use tenkei::{
    Step, compare,
    conformance::{self, Execution, ReportStatus},
    process::{Completion, run as execute},
    read_trace,
};

pub const USAGE: &str =
    "tenkei check <law> <trace.itf.json> [--timeout-ms <ms>] -- <program> [args...]";

pub fn read_json_source(input: impl Read) -> Result<String, Box<dyn Error>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut source = String::new();
    input.take(LIMIT + 1).read_to_string(&mut source)?;
    if source.len() as u64 > LIMIT {
        return Err("JSON input exceeds 16 MiB".into());
    }
    Ok(source)
}

pub fn run(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let [law, file, options @ ..] = args else {
        return Err(USAGE.into());
    };
    let (timeout, program, args) = match options {
        [separator, program, args @ ..] if separator == "--" => (30_000, program, args),
        [flag, millis, separator, program, args @ ..]
            if flag == "--timeout-ms" && separator == "--" =>
        {
            (millis.parse::<u64>()?, program, args)
        }
        _ => return Err(USAGE.into()),
    };
    if law.trim().is_empty() || timeout == 0 {
        return Err(USAGE.into());
    }
    let steps = read_trace(&read_json_source(File::open(file)?)?)?;
    let actual = drive(&steps, timeout, &Driver::Program { program, args })?;
    let expected: Vec<_> = steps.into_iter().map(|step| step.expected).collect();
    if let Err(diff) = compare(law, &expected, &actual) {
        eprintln!("{}", serde_json::to_string(&diff)?);
        return Ok(ExitCode::FAILURE);
    }
    println!("{law} passed ({} observations)", actual.len());
    Ok(ExitCode::SUCCESS)
}

enum Driver<'a> {
    Program {
        program: &'a str,
        args: &'a [String],
    },
    Test {
        binary: TestBinary,
        name: &'a str,
    },
}

/// Compile the selected Cargo target and confirm that it contains the named test.
fn cargo_test<'a>(
    selection: &[&str],
    name: &'a str,
    timeout: u64,
) -> Result<Driver<'a>, Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("build.jsonl");
    checked(&mut test_build(selection, &log)?)?;
    let binary = test_binary(&log)?;
    let list = dir.path().join("tests.txt");
    let mut command = test_command(&binary, name);
    command.arg("--list").stdout(File::create(&list)?);
    finish(&mut command, timeout)?;
    let expected = format!("{name}: test");
    if !fs::read_to_string(list)?
        .lines()
        .any(|line| line == expected)
    {
        return Err(format!(
            "no test named {name:?} in {}; pass the full name, including modules",
            selection.join(" ")
        )
        .into());
    }
    Ok(Driver::Test { binary, name })
}

/// Run one test from its package root, as `cargo test` does.
fn test_command(binary: &TestBinary, name: &str) -> Command {
    let mut command = Command::new(&binary.executable);
    command
        .args(["--exact", name, "--include-ignored"])
        .current_dir(&binary.package_root)
        .env("CARGO_MANIFEST_DIR", &binary.package_root)
        .stdin(Stdio::null());
    command
}

fn finish(command: &mut Command, timeout: u64) -> Result<(), Box<dyn Error>> {
    match execute(command, Some(Duration::from_millis(timeout)))? {
        Completion::TimedOut => Err(format!("driver timed out after {timeout} ms").into()),
        Completion::Exited(status) if !status.success() => {
            Err(format!("driver failed: {status}").into())
        }
        Completion::Exited(_) => Ok(()),
    }
}

fn drive(steps: &[Step], timeout: u64, driver: &Driver<'_>) -> Result<Vec<Value>, Box<dyn Error>> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let (input, output) = (dir.join("commands.json"), dir.join("observations.json"));
    let commands: Vec<_> = steps.iter().map(|s| &s.command).collect();
    fs::write(&input, serde_json::to_vec(&commands)?)?;
    let mut command = match driver {
        Driver::Program { program, args } => {
            let mut command = Command::new(program);
            command
                .args(*args)
                .stdin(File::open(&input)?)
                .stdout(File::create(&output)?);
            command
        }
        Driver::Test { binary, name } => {
            let mut command = test_command(binary, name);
            command
                .env("TENKEI_COMMANDS", &input)
                .env("TENKEI_OBSERVATIONS", &output)
                .stdout(io::stderr());
            command
        }
    };
    finish(&mut command, timeout)?;
    let observations = File::open(&output).map_err(|error| match error.kind() {
        ErrorKind::NotFound => "the test passed without writing TENKEI_OBSERVATIONS".into(),
        _ => Box::<dyn Error>::from(error),
    })?;
    Ok(serde_json::from_str(&read_json_source(observations)?)?)
}

pub const CONFORM_USAGE: &str = "tenkei conform <law> --trace <itf>... [--reference <itf>]... [--coverage-base <report.json>] [--timeout-ms <ms>] [--view] ((--lib | --bin NAME | --test NAME) --exact TEST | -- <program> [args...])";

pub fn conform(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let Some((law, rest)) = args.split_first() else {
        return Err(CONFORM_USAGE.into());
    };
    let mut parts = rest.splitn(2, |arg| arg == "--");
    let mut options = parts.next().unwrap_or_default().iter();
    let program = parts.next();
    let mut histories = Vec::new();
    let mut references = Vec::new();
    let mut coverage_base = None;
    let mut timeout = None;
    let mut selection = None;
    let mut exact = None;
    let mut show = false;
    while let Some(flag) = options.next() {
        if flag == "--lib" && selection.is_none() {
            selection = Some(vec!["--lib"]);
            continue;
        }
        if flag == "--view" && !show {
            show = true;
            continue;
        }
        let value = options.next().ok_or(CONFORM_USAGE)?;
        match flag.as_str() {
            "--trace" => histories.push(value),
            "--reference" => references.push(value),
            "--coverage-base" if coverage_base.is_none() => coverage_base = Some(value),
            "--timeout-ms" if timeout.is_none() => timeout = Some(value.parse::<u64>()?),
            "--bin" | "--test" if selection.is_none() => selection = Some(vec![flag, value]),
            "--exact" if exact.is_none() => exact = Some(value),
            _ => return Err(CONFORM_USAGE.into()),
        }
    }
    let timeout = timeout.unwrap_or(30_000);
    if histories.is_empty() || law.trim().is_empty() || timeout == 0 {
        return Err(CONFORM_USAGE.into());
    }
    let baseline = if let Some(path) = coverage_base {
        let report: conformance::Report =
            serde_json::from_str(&read_json_source(File::open(path)?)?)?;
        if report.status != Some(ReportStatus::Passed) {
            return Err("Expected a passing conform report for --coverage-base".into());
        }
        report.validate_baseline(law)?;
        Some(report)
    } else {
        None
    };
    let load = |file: &&String| -> Result<Vec<Step>, Box<dyn Error>> {
        let steps = read_trace(&read_json_source(File::open(file)?)?)?;
        if steps.is_empty() {
            return Err("Expected a nonempty history".into());
        }
        Ok(steps)
    };
    let traces = histories.iter().map(load).collect::<Result<Vec<_>, _>>()?;
    let required = references.iter().map(load).collect::<Result<Vec<_>, _>>()?;
    let driver = match (program, selection, exact) {
        (Some([program, args @ ..]), None, None) => Driver::Program { program, args },
        (None, Some(selection), Some(name)) => cargo_test(&selection, name, timeout)?,
        _ => return Err(CONFORM_USAGE.into()),
    };
    let mut executions = Vec::with_capacity(traces.len());
    for steps in traces {
        let observations = drive(&steps, timeout, &driver)?;
        executions.push(Execution {
            steps,
            observations,
        });
    }
    let mut report = conformance::check(law, &executions, &required)?;
    if let Some(base) = baseline
        && report.passed()
    {
        report.coverage_loss = Some(report.missing_from(&base)?);
    }
    let passed = report.passed();
    report.status = Some(if passed {
        ReportStatus::Passed
    } else {
        ReportStatus::Failed
    });
    let mut json = serde_json::to_value(report)?;
    if let Some(path) = coverage_base {
        json["coverageBase"] = Value::from(path.as_str());
    }
    json["model"] = Value::from("not_run");
    json["scope"] = serde_json::json!({ "traces": histories });
    json["reference"] = serde_json::to_value(&references)?;
    println!("{json}");
    if show && let Err(error) = view::open(&histories, &references, &json.to_string()) {
        eprintln!("{error}");
    }
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
