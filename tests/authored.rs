#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run(script: &str, mutation: Value, timeout: &str) -> (Output, String) {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("rule.rs"),
        "reject
",
    )
    .unwrap();
    fs::write(root.path().join("check.sh"), script).unwrap();
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["add", "rule.rs", "check.sh"]);
    git(
        root.path(),
        &[
            "-c",
            "user.name=Tenkei Test",
            "-c",
            "user.email=tenkei-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "test fixture",
        ],
    );

    fs::write(
        root.path().join("laws.json"),
        json!({
            "laws": [{
                "id":"todo.unique_ids", "statement":"Reject duplicate IDs", "authority":"test",
                "limits":"fixture", "owns":["rule.rs"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(root.path().join("mutation.json"), mutation.to_string()).unwrap();
    fs::write(
        root.path().join("rule.rs"),
        "locally edited
",
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(root.path())
        .args([
            "authored-gap",
            "--manifest",
            "laws.json",
            "--mutation",
            "mutation.json",
            "--output",
            "report",
            "--timeout-ms",
            timeout,
            "--",
            "sh",
            "check.sh",
        ])
        .output()
        .unwrap();
    let original = fs::read_to_string(root.path().join("rule.rs")).unwrap();
    (output, original)
}

fn replacement() -> Value {
    json!({"law":"todo.unique_ids","file":"rule.rs","before":"reject","after":"accept"})
}

fn assert_verdict(output: Output, code: i32, verdict: &str) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["verdict"], verdict);
    report
}

#[test]
fn catches_the_intended_law_without_mutating_local_files() {
    let script = r#"if [ "$(cat rule.rs)" = reject ]; then exit 0; fi
printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
exit 1
"#;
    let (output, local) = run(script, replacement(), "5000");
    let report = assert_verdict(output, 0, "caught");
    assert_eq!(report["evidence"][0]["checkpoint"], "duplicate");
    assert_eq!(
        local,
        "locally edited
"
    );
}

#[test]
fn separates_survivor_unattributed_failure_and_baseline_failure() {
    assert_verdict(run("exit 0", replacement(), "5000").0, 1, "survived");
    assert_verdict(
        run("test \"$(cat rule.rs)\" = reject", replacement(), "5000").0,
        2,
        "unattributed_failure",
    );
    assert_verdict(run("exit 1", replacement(), "5000").0, 4, "baseline_failed");
}

#[test]
fn timeouts_and_unowned_edits_cannot_count_as_detection() {
    assert_verdict(
        run(
            "if [ \"$(cat rule.rs)\" = accept ]; then sleep 5; fi",
            replacement(),
            "250",
        )
        .0,
        3,
        "timeout",
    );
    let mut unowned = replacement();
    unowned["file"] = json!("other.rs");
    let output = run("exit 0", unowned, "5000").0;
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not owned"));
}

#[test]
fn a_signaled_test_cannot_claim_detection_by_printing_a_law_marker() {
    let script = r#"if [ "$(cat rule.rs)" = reject ]; then exit 0; fi
printf '%s
' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
kill -TERM $$
"#;
    let report = assert_verdict(
        run(script, replacement(), "5000").0,
        2,
        "unattributed_failure",
    );
    assert_eq!(report["evidence"], json!([]));
}
