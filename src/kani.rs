use std::{
    error::Error,
    fs::{File, canonicalize},
    io::{Seek, Write},
    process::{Command, ExitCode},
    time::Duration,
};

use tenkei::process::{Completion, run};

pub const USAGE: &str = "tenkei kani <source.rs|Cargo.toml> --harness <fully-qualified-name> [--no-default-features] [--features NAMES]";

pub fn verify(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let [input, flag, harness, options @ ..] = args else {
        return Err(USAGE.into());
    };
    if flag != "--harness" || harness.is_empty() || harness.chars().any(char::is_whitespace) {
        return Err(USAGE.into());
    }
    let path = canonicalize(input)?;
    let mut features = crate::proof_features::Features::default();
    let mut cmd = if path.ends_with("Cargo.toml") {
        let mut cargo = Command::new("cargo");
        cargo.args(["kani", "--manifest-path"]).arg(&path);
        let mut flags = options.iter();
        while let Some(option) = flags.next() {
            if !features.consume(option, &mut flags)? {
                return Err(USAGE.into());
            }
        }
        features.apply(&mut cargo);
        cargo
    } else if options.is_empty() && path.extension().is_some_and(|ext| ext == "rs") {
        let mut kani = Command::new("kani");
        kani.arg(&path);
        kani
    } else {
        return Err(USAGE.into());
    };
    let verdict = if check(&mut cmd, harness)? {
        "verified"
    } else {
        "failed"
    };
    let mut result = serde_json::json!({
        "backend": "kani", "scope": "bounded_harness", "status": verdict, "harness": harness
    });
    if !options.is_empty() {
        result["requested_features"] = serde_json::json!(features.names);
        result["no_default_features"] = features.no_defaults.into();
    }
    println!("{result}");
    Ok(if verdict == "verified" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn check(cmd: &mut Command, harness: &str) -> Result<bool, Box<dyn Error>> {
    run_harness(cmd, harness, "terse").map(|(verified, _)| verified)
}

pub fn cover(cmd: &mut Command, harness: &str) -> Result<String, Box<dyn Error>> {
    let (passed, output) = run_harness(cmd, harness, "regular")?;
    if !passed {
        return Err("Kani failed while exploring the original rule".into());
    }
    Ok(output)
}

fn run_harness(
    cmd: &mut Command,
    harness: &str,
    format: &str,
) -> Result<(bool, String), Box<dyn Error>> {
    let mut log: File = tempfile::tempfile()?;
    cmd.args(["--harness", harness, "--exact", "--output-format", format])
        .stdout(log.try_clone()?);
    let Completion::Exited(status) = run(cmd, Some(Duration::from_secs(600)))? else {
        return Err("Kani timed out after 600 seconds".into());
    };
    log.rewind()?;
    let output = crate::driver::read_json_source(log)?;
    std::io::stderr().write_all(output.as_bytes())?;
    let success = output
        .lines()
        .any(|line| line == "Complete - 1 successfully verified harnesses, 0 failures, 1 total.");
    match status.code() {
        Some(0)
            if success
                && output
                    .lines()
                    .any(|line| line == "VERIFICATION:- SUCCESSFUL") =>
        {
            Ok((true, output))
        }
        Some(1) if output.lines().any(|line| line == "VERIFICATION:- FAILED") => {
            Ok((false, output))
        }
        _ => Err("Kani did not return a verdict for exactly one harness".into()),
    }
}
