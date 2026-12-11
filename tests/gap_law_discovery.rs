#![cfg(unix)]

use std::{fs, path::Path, process::Command};

use serde_json::Value;

fn cargo_fixture(root: &Path) {
    let tenkei = serde_json::to_string(env!("CARGO_MANIFEST_DIR")).unwrap();
    fs::create_dir_all(root.join("tests/support")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[package]\nname = \"oracle-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dev-dependencies]\ntenkei = {{ path = {tenkei} }}\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        r#"pub fn save() -> bool { true }
pub fn receive() -> bool { true }
pub fn unrelated() -> bool { true }

#[cfg(test)]
mod harness {
    tenkei::oracle_test! {
        id: "demo.receive",
        statement: "receives updates",
        authority: "fixture",
        limits: "test",
        owns: ["src/lib.rs#receive"],
        fn incoming() { assert!(crate::receive()); }
    }
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("tests/check.rs"),
        r#"#[path = "support/registrations.rs"]
mod r#type;
"#,
    )
    .unwrap();
    fs::write(
        root.join("tests/support/registrations.rs"),
        r#"tenkei::oracle_test! {
    id: "demo.save",
    statement: "remembers data",
    authority: "fixture",
    limits: "test",
    owns: ["src/lib.rs#save",],
    fn r#match() -> Result<(), String> {
        assert!(oracle_fixture::save());
        Ok(())
    }
}
"#,
    )
    .unwrap();
    // Neither an unrelated invocation in a literal nor an unreachable source
    // file belongs to Cargo's selected test targets.
    fs::write(
        root.join("tests/support/unused.rs"),
        "tenkei::oracle_test! { broken metadata }",
    )
    .unwrap();
    fs::write(root.join("README.md"), "tenkei::oracle_test! { broken }").unwrap();
}

#[test]
fn scans_only_explicit_module_scope_registrations_and_refuses_duplicate_ids() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    cargo_fixture(root);
    fs::write(
        root.join("tests/check.rs"),
        r#"mod local {
    mod tenkei {}
    tenkei::oracle_test! { ignored }
}
mod aliased {
    use other::program as tenkei;
    tenkei::oracle_test! { ignored }
}
mod r#type {
    other::oracle_test! { ignored }
    oracle_test! { ignored }
    tenkei::oracle_test! {
        id: "demo.receive",
        statement: "duplicates library law",
        authority: "fixture",
        limits: "test",
        owns: ["src/lib.rs#receive"],
        fn duplicate() {}
    }
}
"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["gap", "--discover-laws", "--output", "gap"])
        .current_dir(root)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{error}");
    assert!(
        error.contains("law \"demo.receive\" is already registered"),
        "{error}"
    );
    assert!(!root.join("gap").exists());
}

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn real_runner_discovers_library_and_nested_integration_registrations_without_json() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    cargo_fixture(root);
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args(["gap", "--discover-laws", "--output", "gap"])
        .env("CARGO_NET_OFFLINE", "true")
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["status"], "passed");
    let laws = result["laws"].as_array().unwrap();
    assert_eq!(laws.len(), 2);
    assert_eq!(laws[0]["binding"]["law"], "demo.receive");
    assert_eq!(laws[0]["binding"]["test"], "harness::incoming");
    assert!(laws[0]["binding"].get("target").is_none());
    assert_eq!(laws[1]["binding"]["law"], "demo.save");
    assert_eq!(laws[1]["binding"]["test"], "r#type::r#match");
    assert_eq!(laws[1]["binding"]["target"], "check");
    assert!(laws.iter().all(|law| law["baseline"] == "passed"));
    let mutants = result["findings"].as_array().unwrap();
    assert_eq!(mutants.len(), 2);
    assert!(mutants.iter().all(|finding| finding["status"] == "caught"));
}
