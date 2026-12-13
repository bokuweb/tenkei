use std::{
    error::Error,
    fs::File,
    io::{Read, Seek},
    process::{Command, ExitCode},
    time::Duration,
};

use serde_json::Value;
use tenkei::{
    compare,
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
    let mut input = tempfile::tempfile()?;
    let mut output = tempfile::tempfile()?;
    let (commands, expected): (Vec<_>, Vec<_>) =
        steps.into_iter().map(|s| (s.command, s.expected)).unzip();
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
    if let Err(diff) = compare(law, &expected, &actual) {
        eprintln!("{}", serde_json::to_string(&diff)?);
        return Ok(ExitCode::FAILURE);
    }
    println!("{law} passed ({} observations)", actual.len());
    Ok(ExitCode::SUCCESS)
}
