use std::{
    error::Error,
    fs::{self, File},
    io::Write,
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

use serde_json::Value;
use tenkei::process::{Completion, run};

pub const USAGE: &str = "tenkei prove <request.json> [--crate]\ntenkei prove --manifest-path Cargo.toml --proof-dir DIR [--crate | --select FUNCTION]";

fn execute(command: &mut Command) -> Result<Option<i32>, Box<dyn Error>> {
    match run(command, Some(Duration::from_secs(600)))? {
        Completion::TimedOut => Err("Anneal timed out after 600 seconds".into()),
        Completion::Exited(status) => Ok(status.code()),
    }
}

pub fn prove(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let (inputs, whole, selected) = match args {
        [inputs @ .., last] if last == "--crate" => (inputs, true, None),
        [inputs @ .., select, function]
            if select == "--select" && !function.is_empty() && !function.starts_with('-') =>
        {
            (inputs, false, Some(function))
        }
        _ => (args, false, None),
    };
    let mut verify = Command::new("cargo");
    verify.args(["anneal", "verify"]);
    match inputs {
        [file] if selected.is_none() => {
            verify.arg("--request").arg(fs::canonicalize(file)?);
        }
        [manifest, file, proof, dir] if manifest == "--manifest-path" && proof == "--proof-dir" => {
            verify
                .arg(manifest)
                .arg(fs::canonicalize(file)?)
                .arg(proof)
                .arg(fs::canonicalize(dir)?);
            if let Some(function) = selected {
                verify.arg("--select").arg(function);
            }
        }
        _ => return Err(USAGE.into()),
    }
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("receipt.json");
    let status = execute(
        verify
            .args(["--format", "json"])
            .stdout(File::create(&path)?),
    )?;
    let source = crate::driver::read_json_source(File::open(&path)?)?;
    let receipt: Value = serde_json::from_str(&source)?;
    if receipt["schema_version"] != 3 {
        return Err("expected Anneal Receipt Schema v3".into());
    }
    std::io::stdout().write_all(source.as_bytes())?;
    match (status, receipt["status"].as_str()) {
        (Some(1), Some("proof_failed")) => return Ok(ExitCode::FAILURE),
        (Some(0), Some("crate_verified" | "selected_unit_verified")) => {}
        _ => {
            return Err(format!(
                "Anneal did not verify the request (status {})",
                receipt["status"]
            )
            .into());
        }
    }
    if let Some(function) = selected
        && (receipt["status"] != "selected_unit_verified"
            || receipt["scope"]["roots"] != serde_json::json!([function]))
    {
        return Err("Anneal verified a different selection".into());
    }
    let mut inspect = Command::new("cargo");
    inspect.args([
        "anneal",
        "inspect",
        "--require-untainted",
        "--require-containment",
        "--allow-anneal-unstable=capture_alpha,mir_ast,mir_semantics,refinement",
    ]);
    if whole {
        inspect.arg("--require-crate-scope");
    }
    let diagnostics = tmp.path().join("inspection.txt");
    if execute(
        inspect
            .arg(path)
            .stdout(Stdio::from(File::create(&diagnostics)?)),
    )? != Some(0)
    {
        eprintln!("{}", fs::read_to_string(diagnostics)?);
        return Err("Anneal receipt did not meet the requested policy".into());
    }
    Ok(ExitCode::SUCCESS)
}
