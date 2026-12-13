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

pub const USAGE: &str = "tenkei prove <request.json> [--crate]\ntenkei prove --manifest-path Cargo.toml --proof-dir DIR [--no-default-features] [--features NAMES] [--crate | --exclude-trait TRAIT | --select FUNCTION | --instantiate JSON]";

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

pub fn prove(args: &[String], mut output: impl Write) -> Result<ExitCode, Box<dyn Error>> {
    let mut verify = Command::new("cargo");
    verify.args(["anneal", "verify"]);
    let (options, args_from_manifest) = match args {
        [manifest, file, proof, dir, options @ ..]
            if manifest == "--manifest-path" && proof == "--proof-dir" =>
        {
            verify
                .arg(manifest)
                .arg(fs::canonicalize(file)?)
                .arg(proof)
                .arg(fs::canonicalize(dir)?);
            (options, true)
        }
        [file, rest @ ..] if rest.is_empty() || rest == ["--crate"] => {
            verify.arg("--request").arg(fs::canonicalize(file)?);
            (rest, false)
        }
        _ => return Err(USAGE.into()),
    };
    let mut whole = false;
    let mut excluded = Vec::new();
    let mut selected = Selection::default();
    let mut features = crate::proof_features::Features::default();
    let mut args = options.iter();
    while let Some(flag) = args.next() {
        if flag == "--crate" && !whole {
            whole = true;
            continue;
        }
        if features.consume(flag, &mut args)? {
            continue;
        }
        let arg = args.next().ok_or(USAGE)?;
        if arg.trim().is_empty() || arg.starts_with('-') {
            return Err(USAGE.into());
        }
        match flag.as_str() {
            "--exclude-trait" => {
                if !matches!(
                    arg.as_str(),
                    "core::fmt::Debug" | "core::fmt::Display" | "core::error::Error"
                ) || excluded.contains(arg)
                {
                    return Err(USAGE.into());
                }
                excluded.push(arg.clone());
            }
            "--select" => selected.roots.push(arg.clone()),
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
        verify.arg(flag).arg(arg);
    }
    let has_selection = !selected.roots.is_empty() || !selected.instantiations.is_empty();
    if (whole && has_selection) || (!excluded.is_empty() && (whole || has_selection)) {
        return Err(USAGE.into());
    }
    features.apply(&mut verify);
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
    output.write_all(source.as_bytes())?;
    match (status, receipt["status"].as_str()) {
        (Some(1), Some("proof_failed")) => {
            eprintln!("Anneal returned proof_failed for the requested scope");
            return Ok(ExitCode::FAILURE);
        }
        (Some(0), Some("crate_verified" | "selected_unit_verified")) => {}
        _ => {
            return Err(format!(
                "Anneal did not verify the request (status {})",
                receipt["status"]
            )
            .into());
        }
    }
    if features.no_defaults || !features.names.is_empty() {
        let cfg: Vec<String> = Vec::deserialize(&receipt["configuration"]["cfg"])?;
        if features
            .names
            .iter()
            .any(|name| !cfg.contains(&format!("feature=\"{name}\"")))
            || (features.no_defaults && features.names.is_empty() && !cfg.is_empty())
        {
            return Err("Anneal verified a different feature configuration".into());
        }
    }
    if has_selection && !selected.matches(&receipt) {
        return Err("Anneal verified a different selection".into());
    }
    if args_from_manifest && !has_selection {
        let mut actual = match receipt["scope"].get("excluded_traits") {
            Some(traits) => Vec::<String>::deserialize(traits)?,
            None => Vec::new(),
        };
        actual.sort();
        excluded.sort();
        if receipt["status"] != "crate_verified"
            || receipt["scope"]["kind"] != "crate"
            || actual != excluded
        {
            return Err("Anneal verified a different crate scope".into());
        }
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
