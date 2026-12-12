use std::{
    error::Error,
    fs::{self, File},
    io::Write,
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

use serde::Deserialize;
use serde_json::Value;
use tenkei::process::{Completion, run};

pub const USAGE: &str = "tenkei prove <request.json> [--crate]\ntenkei prove --manifest-path Cargo.toml --proof-dir DIR [--crate | --select FUNCTION | --instantiate JSON]";

fn execute(command: &mut Command) -> Result<Option<i32>, Box<dyn Error>> {
    match run(command, Some(Duration::from_secs(600)))? {
        Completion::TimedOut => Err("Anneal timed out after 600 seconds".into()),
        Completion::Exited(status) => Ok(status.code()),
    }
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Instance {
    path: String,
    args: Vec<String>,
}

#[derive(Default, Deserialize, PartialEq)]
struct Selection {
    roots: Vec<String>,
    #[serde(default)]
    instantiations: Vec<Instance>,
}

impl Selection {
    fn matches(mut self, receipt: &Value) -> bool {
        if receipt["status"] != "selected_unit_verified"
            || receipt["scope"]["kind"] != "selected_unit"
        {
            return false;
        }
        let Ok(mut actual) = Self::deserialize(&receipt["scope"]) else {
            return false;
        };
        self.roots.sort();
        self.instantiations.sort();
        actual.roots.sort();
        actual.instantiations.sort();
        self == actual
    }
}

pub fn prove(args: &[String]) -> Result<ExitCode, Box<dyn Error>> {
    let mut verify = Command::new("cargo");
    verify.args(["anneal", "verify"]);
    let options = match args {
        [manifest, file, proof, dir, options @ ..]
            if manifest == "--manifest-path" && proof == "--proof-dir" =>
        {
            verify
                .arg(manifest)
                .arg(fs::canonicalize(file)?)
                .arg(proof)
                .arg(fs::canonicalize(dir)?);
            options
        }
        [file, rest @ ..] if rest.is_empty() || rest == ["--crate"] => {
            verify.arg("--request").arg(fs::canonicalize(file)?);
            rest
        }
        _ => return Err(USAGE.into()),
    };
    let whole = options == ["--crate"];
    let mut selected = Selection::default();
    if !whole {
        for pair in options.chunks(2) {
            let [flag, arg] = pair else {
                return Err(USAGE.into());
            };
            match flag.as_str() {
                "--select" if !arg.trim().is_empty() && !arg.starts_with('-') => {
                    selected.roots.push(arg.clone())
                }
                "--instantiate" => {
                    let instance: Instance = serde_json::from_str(arg)?;
                    if instance.path.trim().is_empty()
                        || instance.args.is_empty()
                        || instance.args.iter().any(|value| value.trim().is_empty())
                    {
                        return Err(USAGE.into());
                    }
                    selected.instantiations.push(instance);
                }
                _ => return Err(USAGE.into()),
            }
            verify.args(pair);
        }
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
    if !whole && !options.is_empty() && !selected.matches(&receipt) {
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
