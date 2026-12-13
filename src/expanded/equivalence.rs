use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

use super::{Failure, Features, compile};

mod synthesis;
pub(super) use synthesis::synthesize;

fn project(
    root: &Path,
    manifest: &Path,
    features: &Features,
    compare: bool,
) -> Result<std::path::PathBuf, Failure> {
    let metadata = root.join("metadata.json");
    compile(
        Command::new("cargo")
            .args([
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--offline",
                "--locked",
                "--manifest-path",
            ])
            .arg(manifest)
            .stdout(fs::File::create(&metadata)?),
    )?;
    let metadata: Value = serde_json::from_slice(&fs::read(metadata)?)?;
    let package = metadata["packages"]
        .as_array()
        .ok_or("no Cargo packages")?
        .iter()
        .find(|p| p["manifest_path"].as_str().map(Path::new) == Some(manifest))
        .ok_or("expected a package manifest for scalar equivalence")?;
    let workspace = Path::new(
        metadata["workspace_root"]
            .as_str()
            .ok_or("missing workspace root")?,
    );
    let dir = root.join(if compare { "equivalence" } else { "synthesis" });
    let subject = if compare {
        r#"subject = { path = "../subject" }"#
    } else {
        ""
    };
    fs::create_dir_all(dir.join("src"))?;
    fs::copy(workspace.join("Cargo.lock"), dir.join("Cargo.lock"))?;
    let project = dir.join("Cargo.toml");
    fs::write(
        &project,
        format!(
            r#"[package]
name = "tenkei-equivalence"
version = "0.0.0"
edition = "2021"

[workspace]

[dependencies]
{subject}
original = {{ package = {}, path = {}, default-features = {}, features = {} }}
"#,
            package["name"],
            json!(manifest.parent().ok_or("missing package directory")?),
            !features.no_defaults,
            json!(features.names)
        ),
    )?;

    Ok(dir)
}

struct Harness {
    source: String,
    observed: String,
    args: Vec<String>,
}

fn harness(function: &str, inputs: &super::scalar::Inputs, name: &str) -> Result<Harness, Failure> {
    let mut harness = format!("#[kani::proof]\nfn {name}() {{\n");
    let target = if let Some(selected) = &inputs.selected {
        harness.push_str(&format!(
            "    fn same_item<F>(item: F, _: F) -> F {{ item }}\n    let selected = {{ use ::original::*; same_item(::original::{function}, ::original::{selected}) }};\n"
        ));
        "selected".to_owned()
    } else {
        format!("original::{function}")
    };
    let invoke = |arguments: &[String]| format!("{target}({})", arguments.join(", "));
    let mut args = Vec::new();
    for param in &inputs.parameters {
        let name = &param.name;
        harness.push_str(&format!("    let {name}: {} = kani::any();\n", param.ty));
        args.push(if param.nonzero {
            format!("{name} != 0")
        } else {
            name.clone()
        });
    }
    if !inputs.predicates.is_empty() {
        args.clone_from(&inputs.predicates);
    }
    let observed = if let Some(change) = &inputs.change {
        let mut original = inputs.original.clone();
        let record = original[change.index]
            .strip_prefix("&mut ")
            .ok_or("expected mutable argument")?;
        let field = &change.path;
        harness.push_str(&format!(
            "    let mut state = {record};\n    let before = state.{field};\n"
        ));
        original[change.index] = "&mut state".into();
        let call = invoke(&original);
        if let Some(amount) = change.delta {
            harness.push_str(&format!(
                "    let accepted = {call};\n    let delta = i128::from(state.{field}) - i128::from(before);\n    assert!(delta == if accepted {{ {amount}_i128 }} else {{ 0 }});\n"
            ));
            "accepted".into()
        } else {
            harness.push_str(&format!("    let _ = {call};\n"));
            format!("(before != state.{field})")
        }
    } else {
        invoke(&inputs.original)
    };
    Ok(Harness {
        source: harness,
        observed,
        args,
    })
}

fn kani(dir: &Path) -> Command {
    let mut command = Command::new("cargo");
    command
        .env("CARGO_NET_OFFLINE", "true")
        .args(["kani", "--manifest-path"])
        .arg(dir.join("Cargo.toml"));
    command
}

pub(super) fn check(
    root: &Path,
    manifest: &Path,
    features: &Features,
    function: &str,
    inputs: &super::scalar::Inputs,
) -> Result<Value, Failure> {
    let dir = project(root, manifest, features, true)?;
    let name = super::entry_path(function).rsplit("::").next().unwrap();
    let Harness {
        source: mut harness,
        observed,
        args,
    } = harness(function, inputs, "compare_returns")?;
    let args = args.join(", ");
    harness.push_str(&format!(
        "    assert!({observed} == subject::{name}({args}));\n}}\n"
    ));
    fs::write(dir.join("src/lib.rs"), &harness)?;
    let verified = crate::kani::check(&mut kani(&dir), "compare_returns")?;
    Ok(json!({
        "backend": "kani",
        "scope": "bounded_comparison",
        "status": if verified { "verified" } else { "failed" },
        "harness": harness,
    }))
}
