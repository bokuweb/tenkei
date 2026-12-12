use std::{
    error::Error,
    fs::{File, canonicalize},
    io::{Seek, Write},
    process::{Command, ExitCode},
    time::Duration,
};

use tenkei::process::{Completion, run};

pub const USAGE: &str = "tenkei kani <source.rs|Cargo.toml> --harness <fully-qualified-name>";

pub fn verify(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let [input, flag, harness] = args else {
        return Err(USAGE.into());
    };
    if flag != "--harness" || harness.is_empty() || harness.chars().any(char::is_whitespace) {
        return Err(USAGE.into());
    }
    let path = canonicalize(input)?;
    let mut cmd = if path.ends_with("Cargo.toml") {
        let mut cargo = Command::new("cargo");
        cargo.args(["kani", "--manifest-path"]).arg(&path);
        cargo
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let mut kani = Command::new("kani");
        kani.arg(&path);
        kani
    } else {
        return Err(USAGE.into());
    };
    let mut log: File = tempfile::tempfile()?;
    cmd.args(["--harness", harness, "--exact", "--output-format", "terse"])
        .stdout(log.try_clone()?);
    let Completion::Exited(status) = run(&mut cmd, Some(Duration::from_secs(600)))? else {
        return Err("Kani timed out after 600 seconds".into());
    };
    log.rewind()?;
    let output = crate::driver::read_json_source(log)?;
    std::io::stderr().write_all(output.as_bytes())?;
    let success = output
        .lines()
        .any(|line| line == "Complete - 1 successfully verified harnesses, 0 failures, 1 total.");
    let verdict = match status.code() {
        Some(0)
            if success
                && output
                    .lines()
                    .any(|line| line == "VERIFICATION:- SUCCESSFUL") =>
        {
            "verified"
        }
        Some(1) if output.lines().any(|line| line == "VERIFICATION:- FAILED") => "failed",
        _ => return Err("Kani did not return a verdict for exactly one harness".into()),
    };
    println!(
        "{}",
        serde_json::json!({"backend":"kani","status":verdict,"harness":harness})
    );
    Ok(if verdict == "verified" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
