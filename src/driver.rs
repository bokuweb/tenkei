use std::{
    error::Error,
    fs::File,
    io::{Read, Seek},
    process::{Command, ExitCode},
    time::Duration,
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
    let actual = drive(&steps, timeout, program, args)?;
    let expected: Vec<_> = steps.into_iter().map(|step| step.expected).collect();
    if let Err(diff) = compare(law, &expected, &actual) {
        eprintln!("{}", serde_json::to_string(&diff)?);
        return Ok(ExitCode::FAILURE);
    }
    println!("{law} passed ({} observations)", actual.len());
    Ok(ExitCode::SUCCESS)
}

fn drive(
    steps: &[Step],
    timeout: u64,
    program: &str,
    args: &[String],
) -> Result<Vec<Value>, Box<dyn Error>> {
    let mut input = tempfile::tempfile()?;
    let mut output = tempfile::tempfile()?;
    let commands: Vec<_> = steps.iter().map(|s| &s.command).collect();
    serde_json::to_writer(&input, &commands)?;
    input.rewind()?;
    let mut command = Command::new(program);
    command.args(args).stdin(input).stdout(output.try_clone()?);
    match execute(&mut command, Some(Duration::from_millis(timeout)))? {
        Completion::TimedOut => return Err(format!("driver timed out after {timeout} ms").into()),
        Completion::Exited(status) if !status.success() => {
            return Err(format!("driver failed: {status}").into());
        }
        _ => {}
    }
    output.rewind()?;
    let actual: Vec<Value> = serde_json::from_str(&read_json_source(output)?)?;
    Ok(actual)
}

pub const CONFORM_USAGE: &str = "tenkei conform <law> --trace <itf>... [--reference <itf>]... [--coverage-base <report.json>] [--timeout-ms <ms>] -- <program> [args...]";

pub fn conform(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let Some((law, rest)) = args.split_first() else {
        return Err(CONFORM_USAGE.into());
    };
    let mut parts = rest.splitn(2, |arg| arg == "--");
    let options = parts.next().unwrap_or_default();
    let Some((program, args)) = parts.next().and_then(|items| items.split_first()) else {
        return Err(CONFORM_USAGE.into());
    };
    let mut histories = Vec::new();
    let mut references = Vec::new();
    let mut coverage_base = None;
    let mut timeout = None;
    for pair in options.chunks(2) {
        let [flag, value] = pair else {
            return Err(CONFORM_USAGE.into());
        };
        match flag.as_str() {
            "--trace" => histories.push(value),
            "--reference" => references.push(value),
            "--coverage-base" if coverage_base.is_none() => coverage_base = Some(value),
            "--timeout-ms" if timeout.is_none() => timeout = Some(value.parse::<u64>()?),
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
    let mut executions = Vec::with_capacity(traces.len());
    for steps in traces {
        let observations = drive(&steps, timeout, program, args)?;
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
    json["reference"] = serde_json::to_value(references)?;
    println!("{json}");
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
