use std::{
    error::Error,
    fs, io,
    path::Path,
    process::{Command, ExitCode},
    time::Duration,
};

use serde_json::{Value, json};
use syn::{Item, spanned::Spanned};
use tenkei::process::{Completion, run};

use crate::{anneal, proof_features::Features};

type Failure = Box<dyn Error>;
const TOOLCHAIN: &str = "nightly-2026-08-21";
const TARGET: &str = "x86_64-unknown-linux-gnu";
pub const USAGE: &str = "tenkei prove-expanded --manifest-path Cargo.toml --proof-dir DIR --function PATH [--no-default-features] [--features NAMES]";

fn compile(command: &mut Command) -> Result<(), Failure> {
    match run(command, Some(Duration::from_secs(600)))? {
        Completion::Exited(status) if status.success() => Ok(()),
        Completion::Exited(status) => Err(format!("Rust compilation failed ({status})").into()),
        Completion::TimedOut => Err("Rust compilation timed out".into()),
    }
}

fn extract<'a>(source: &'a str, path: &str) -> Result<&'a str, Failure> {
    let file = syn::parse_file(source)?;
    let mut items = &file.items;
    let mut parts = path.split("::").peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            for item in items {
                if let Item::Fn(f) = item
                    && f.sig.ident == part
                {
                    if !f.sig.generics.params.is_empty()
                        || f.sig.asyncness.is_some()
                        || f.sig.abi.is_some()
                    {
                        return Err("expected a monomorphic Rust function".into());
                    }
                    let start = f.span().byte_range().start;
                    let end = f.block.brace_token.span.close().byte_range().end;
                    return source
                        .get(start..end)
                        .ok_or("invalid expanded source span".into());
                }
            }
            break;
        }
        items = items
            .iter()
            .find_map(|item| match item {
                Item::Mod(module) if module.ident == part => {
                    module.content.as_ref().map(|(_, items)| items)
                }
                _ => None,
            })
            .ok_or("module missing from the expanded crate")?;
    }
    Err("function missing from the expanded crate".into())
}

fn body<'a>(mir: &'a str, name: &str) -> Result<&'a str, Failure> {
    let prefix = format!("fn {name}(");
    let mut matches = mir
        .match_indices(&prefix)
        .filter(|(i, _)| *i == 0 || mir.as_bytes()[i - 1] == b'\n');
    let (start, _) = matches.next().ok_or("function missing from compiler MIR")?;
    if matches.next().is_some() {
        return Err("ambiguous function in compiler MIR".into());
    }
    let end = mir[start..]
        .find("\n}\n")
        .ok_or("incomplete compiler MIR")?;
    Ok(&mir[start..start + end + 2])
}

fn prepare(
    root: &Path,
    manifest: &Path,
    features: &Features,
    function: &str,
) -> Result<Value, Failure> {
    let cargo = || {
        let mut command = Command::new("rustup");
        command
            .args([
                "run",
                TOOLCHAIN,
                "cargo",
                "rustc",
                "--locked",
                "--offline",
                "--release",
                "--lib",
                "--target",
                TARGET,
                "--manifest-path",
            ])
            .arg(manifest)
            .arg("--target-dir")
            .arg(root.join("target"));
        features.apply(&mut command);
        command.arg("--");
        command
    };
    let expanded = root.join("expanded.rs");
    let original = root.join("cargo.mir");
    compile(cargo().args(["-Zunpretty=expanded", "-o"]).arg(&expanded))?;
    compile(
        cargo()
            .arg("-Ztrim-diagnostic-paths=no")
            .arg(format!("--emit=mir={}", original.display())),
    )?;
    let file = fs::read_to_string(expanded)?;
    let source = extract(&file, function)?;
    let name = function.rsplit("::").next().ok_or(USAGE)?;
    let isolated = root.join("isolated.mir");
    let dir = root.join("subject");
    fs::create_dir_all(dir.join("src"))?;
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"subject\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    let lib = dir.join("src/lib.rs");
    fs::write(&lib, source)?;
    compile(
        Command::new("rustup")
            .args([
                "run",
                TOOLCHAIN,
                "rustc",
                "--target",
                TARGET,
                "--edition=2021",
                "--crate-type=lib",
                "-O",
                "-Ztrim-diagnostic-paths=no",
                "--emit=mir",
                "-o",
            ])
            .arg(&isolated)
            .arg(lib),
    )?;
    let mir = fs::read_to_string(original)?;
    let expected = body(&mir, function)?;
    let isolated_mir = fs::read_to_string(isolated)?;
    let actual = body(&isolated_mir, name)?;
    if expected.split_once('(').map(|(_, rest)| rest)
        != actual.split_once('(').map(|(_, rest)| rest)
    {
        return Err("expanded function differs from Cargo MIR".into());
    }
    Ok(json!({
        "kind": "expanded_function", "function": function, "toolchain": TOOLCHAIN, "target": TARGET,
        "features": features.names, "no_default_features": features.no_defaults,
        "source": source, "mir": expected
    }))
}

pub fn prove(args: &[String]) -> Result<ExitCode, Failure> {
    let [manifest, file, proof, dir, flag, function, flags @ ..] = args else {
        return Err(USAGE.into());
    };
    if manifest != "--manifest-path"
        || proof != "--proof-dir"
        || flag != "--function"
        || function
            .split("::")
            .any(|s| syn::parse_str::<syn::Ident>(s).is_err())
    {
        return Err(USAGE.into());
    }
    let mut features = Features::default();
    let mut iter = flags.iter();
    while let Some(flag) = iter.next() {
        if !features.consume(flag, &mut iter)? {
            return Err(USAGE.into());
        }
    }
    let root = tempfile::tempdir()?;
    let mut report = prepare(root.path(), &fs::canonicalize(file)?, &features, function)?;
    let mut receipt = Vec::new();
    let code = anneal::prove(
        &[
            manifest.clone(),
            root.path().join("subject/Cargo.toml").display().to_string(),
            proof.clone(),
            dir.clone(),
            "--select".into(),
            function.rsplit("::").next().unwrap().into(),
        ],
        &mut receipt,
    )?;
    report["receipt"] = serde_json::from_slice(&receipt)?;
    serde_json::to_writer(io::stdout(), &report)?;
    Ok(code)
}
