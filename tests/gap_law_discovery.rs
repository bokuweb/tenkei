#![cfg(unix)]

use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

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
fn scans_only_explicit_module_scope_registrations_and_refuses_duplicate_ids_in_one_file() {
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
        statement: "same ID as a law in the library",
        authority: "fixture",
        limits: "test",
        owns: ["src/lib.rs#receive"],
        fn receive() {}
    }
}
tenkei::oracle_test! {
    id: "demo.receive",
    statement: "duplicates a law in this file",
    authority: "fixture",
    limits: "test",
    owns: ["src/lib.rs#receive"],
    fn duplicate() {}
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
    assert!(error.contains("tests/check.rs"), "{error}");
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
        .env_remove("CARGO_TARGET_DIR")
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

#[test]
#[ignore = "requires cargo-mutants 27.1.0"]
fn real_runner_isolates_equal_ids_and_test_names_in_separate_source_files() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    cargo_fixture(root);
    fs::remove_file(root.join("tests/check.rs")).unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "pub fn first() -> bool { true }\npub fn second() -> bool { true }\npub fn shared() -> bool { true }\n",
    )
    .unwrap();
    fs::write(
        root.join("tests/first.rs"),
        r##"tenkei::oracle_test! {
    id: "demo.duplicate",
    statement: "checks the first and shared functions",
    authority: "fixture",
    limits: "test",
    owns: ["src/lib.rs#first", "src/lib.rs#shared"],
    fn verify() {
        if !(oracle_fixture::first() && oracle_fixture::shared()) {
            println!(
                "TENKEI_ORACLE_ROUTED_VIOLATION {}",
                r#"{"test":"verify","route":{"kind":"constructed","name":"first-history"},"kind":"behavior","witness":{"law":"demo.duplicate","checkpoint":"verify","path":""}}"#,
            );
            panic!("first harness rejected the mutant");
        }
    }
}
"##,
    )
    .unwrap();
    fs::write(
        root.join("tests/second.rs"),
        r##"tenkei::oracle_test! {
    id: "demo.duplicate",
    statement: "checks only the second function",
    authority: "fixture",
    limits: "test",
    owns: ["src/lib.rs#second", "src/lib.rs#shared"],
    fn verify() {
        if !oracle_fixture::second() {
            println!(
                "TENKEI_ORACLE_ROUTED_VIOLATION {}",
                r#"{"test":"other_test","route":{"kind":"constructed","name":"second-history"},"kind":"behavior","witness":{"law":"demo.duplicate","checkpoint":"verify","path":""}}"#,
            );
            panic!("second harness rejected the mutant without matching evidence");
        }
    }
}
"##,
    )
    .unwrap();

    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--discover-laws",
            "--require-reproducible",
            "--output",
            "gap",
        ])
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_NET_OFFLINE", "true")
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["status"], "gaps");
    let laws = result["laws"].as_array().unwrap();
    assert_eq!(laws.len(), 2);
    for (law, target) in laws.iter().zip(["first", "second"]) {
        assert_eq!(
            law["binding"],
            json!({
                "law": "demo.duplicate",
                "package": "oracle-fixture",
                "target": target,
                "test": "verify",
                "file": format!("tests/{target}.rs"),
            })
        );
        assert_eq!(law["baseline"], "passed");
    }
    let finding = |findings: &Value, function: &str| {
        findings
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| {
                finding["mutant"]["name"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("replace {function} ->"))
            })
            .unwrap()
            .clone()
    };
    let shared = finding(&result["findings"], "shared");
    assert_eq!(shared["status"], "caught");
    assert_eq!(
        shared["owners"],
        json!([
            {"file": "tests/first.rs", "law": "demo.duplicate", "status": "caught"},
            {"file": "tests/second.rs", "law": "demo.duplicate", "status": "survived"},
        ])
    );
    let first = finding(&result["findings"], "first");
    assert_eq!(
        first["owners"],
        json!([{"file": "tests/first.rs", "law": "demo.duplicate", "status": "caught"}])
    );
    let second = finding(&result["findings"], "second");
    assert_eq!(
        second["owners"],
        json!([{"file": "tests/second.rs", "law": "demo.duplicate", "status": "unattributed_failure"}])
    );
    let first_shared = finding(&laws[0]["report"]["findings"], "shared");
    let second_shared = finding(&laws[1]["report"]["findings"], "shared");
    assert_eq!(first_shared["routed_evidence"][0]["test"], "verify");
    assert_eq!(
        first_shared["routed_evidence"][0]["route"]["name"],
        "first-history"
    );
    assert!(second_shared.get("routed_evidence").is_none());
    let second_failed = finding(&laws[1]["report"]["findings"], "second");
    assert_eq!(second_failed["routed_evidence"][0]["test"], "other_test");
    assert_eq!(
        second_failed["routed_evidence"][0]["route"]["name"],
        "second-history"
    );

    let selected = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--discover-laws",
            "--law",
            "demo.duplicate",
            "--law-file",
            "tests/first.rs",
            "--test-name",
            "verify",
            "--require-reproducible",
            "--output",
            "selected-gap",
        ])
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_NET_OFFLINE", "true")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&selected.stderr),
        String::from_utf8_lossy(&selected.stdout)
    );
    let selected: Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(selected["laws"].as_array().unwrap().len(), 1);
    assert_eq!(selected["laws"][0]["binding"], laws[0]["binding"]);
    assert_eq!(
        finding(&selected["findings"], "shared")["owners"],
        json!([{"file": "tests/first.rs", "law": "demo.duplicate", "status": "caught"}])
    );

    let unmatched = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--discover-laws",
            "--test-name",
            "other_test",
            "--output",
            "unmatched-gap",
        ])
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_NET_OFFLINE", "true")
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(unmatched.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&unmatched.stderr).contains("no discovered laws match"));
    assert!(!root.join("unmatched-gap").exists());
}
