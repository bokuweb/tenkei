use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

use super::{Failure, Features, compile};

pub(super) fn check(
    root: &Path,
    manifest: &Path,
    features: &Features,
    function: &str,
) -> Result<Value, Failure> {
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
    let dir = root.join("equivalence");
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
subject = {{ path = "../subject" }}
original = {{ package = {}, path = {}, default-features = {}, features = {} }}
"#,
            package["name"],
            json!(manifest.parent().ok_or("missing package directory")?),
            !features.no_defaults,
            json!(features.names)
        ),
    )?;

    let source = fs::read_to_string(root.join("subject/src/lib.rs"))?;
    let model = syn::parse_str::<syn::ItemFn>(&source)?;
    let name = model.sig.ident;
    let mut args = Vec::new();
    let mut harness = String::from("#[kani::proof]\nfn compare_returns() {\n");
    for i in 0..model.sig.inputs.len() {
        let arg = format!("arg{i}");
        harness.push_str(&format!("    let {arg} = kani::any();\n"));
        args.push(arg);
    }
    let args = args.join(", ");
    harness.push_str(&format!(
        "    assert!(original::{function}({args}) == subject::{name}({args}));\n}}\n"
    ));
    fs::write(dir.join("src/lib.rs"), &harness)?;
    let verified = crate::kani::check(
        Command::new("cargo")
            .env("CARGO_NET_OFFLINE", "true")
            .args(["kani", "--manifest-path"])
            .arg(project),
        "compare_returns",
    )?;
    Ok(json!({
        "backend": "kani",
        "status": if verified { "verified" } else { "failed" },
        "harness": harness,
    }))
}
