#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};
use tenkei::{
    evidence::{EvidenceKind, LawEvidence, RoutedLawEvidence},
    registry::HistoryRoute,
};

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

fn fixture(script: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("rule.rs"),
        "reject
",
    )
    .unwrap();
    fs::write(root.path().join("check.sh"), script).unwrap();
    fs::write(root.path().join("second.rs"), "on\n").unwrap();
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["add", "rule.rs", "second.rs", "check.sh"]);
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
                "limits":"fixture", "owns":["rule.rs", "second.rs"]
            }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.path().join("rule.rs"),
        "locally edited
",
    )
    .unwrap();

    root
}

fn invoke(root: &Path, edit: &[&str], timeout: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .current_dir(root)
        .args(["authored-gap", "--manifest", "laws.json"])
        .args(edit)
        .args([
            "--output",
            "report",
            "--timeout-ms",
            timeout,
            "--",
            "sh",
            "check.sh",
        ])
        .output()
        .unwrap()
}

fn run(script: &str, mutation: Value, timeout: &str) -> (Output, String) {
    let root = fixture(script);
    fs::write(root.path().join("mutation.json"), mutation.to_string()).unwrap();
    let output = invoke(root.path(), &["--mutation", "mutation.json"], timeout);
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

fn patch(root: &Path, content: &str) -> Output {
    fs::write(root.join("mutation.patch"), content).unwrap();
    invoke(
        root,
        &["--patch", "mutation.patch", "--law", "todo.unique_ids"],
        "5000",
    )
}

#[test]
fn applies_owned_text_patch_to_archived_files_only() {
    let root = fixture(
        r#"if [ "$(cat rule.rs)" = reject ] && [ "$(cat second.rs)" = on ]; then exit 0; fi
if [ "$(cat rule.rs)" = accept ] && [ "$(cat second.rs)" = off ]; then
  printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
fi
exit 1
"#,
    );
    let output = patch(
        root.path(),
        "\
diff --git a/rule.rs b/rule.rs
--- a/rule.rs
+++ b/rule.rs
@@ -1 +1 @@
-reject
+accept
diff --git a/second.rs b/second.rs
--- a/second.rs
+++ b/second.rs
@@ -1 +1 @@
-on
+off
",
    );
    let report = assert_verdict(output, 0, "caught");
    assert_eq!(report["file"], Value::Null);
    assert_eq!(report["files"], json!(["rule.rs", "second.rs"]));
    assert_eq!(
        fs::read_to_string(root.path().join("rule.rs")).unwrap(),
        "locally edited\n"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("second.rs")).unwrap(),
        "on\n"
    );
}

#[test]
fn rejects_unowned_and_structural_patches_before_running_tests() {
    let root = fixture("exit 0\n");
    let unowned = patch(
        root.path(),
        "\
diff --git a/check.sh b/check.sh
--- a/check.sh
+++ b/check.sh
@@ -1 +1 @@
-exit 0
+exit 1
",
    );
    assert!(String::from_utf8_lossy(&unowned.stderr).contains("not owned"));
    let mode = patch(
        root.path(),
        "\
diff --git a/rule.rs b/rule.rs
old mode 100644
new mode 100755
",
    );
    assert!(String::from_utf8_lossy(&mode.stderr).contains("changing file modes"));
    assert!(!root.path().join("report").exists());
}

#[test]
fn a_baseline_law_violation_invalidates_a_successful_test_exit() {
    let script = r#"printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
test "$(cat rule.rs)" = reject
"#;
    let report = assert_verdict(run(script, replacement(), "5000").0, 4, "baseline_failed");
    assert_eq!(report["evidence"], json!([]));
}

#[test]
fn strict_authored_gap_requires_a_reproducible_route_from_the_named_law() {
    let mut record = RoutedLawEvidence {
        test: "rejects_duplicate".into(),
        route: HistoryRoute::FixedSeed { seed: 42 },
        kind: EvidenceKind::Behavior,
        witness: LawEvidence {
            law: "todo.unique_ids".into(),
            checkpoint: "duplicate".into(),
            path: "/status".into(),
        },
    };
    let run = |script: &str| {
        let root = fixture(&format!(
            "test \"$RUST_TEST_NOCAPTURE\" = 1 || exit 91\n{script}"
        ));
        fs::write(root.path().join("mutation.json"), replacement().to_string()).unwrap();
        invoke(
            root.path(),
            &["--mutation", "mutation.json", "--require-reproducible"],
            "5000",
        )
    };
    let mutant_only = |record: &RoutedLawEvidence| {
        format!(
            "if [ \"$(cat rule.rs)\" = reject ]; then exit 0; fi\nprintf '%s\n' '{record}'\nexit 1\n"
        )
    };
    let caught = assert_verdict(run(&mutant_only(&record)), 0, "caught");
    assert_eq!(caught["routed_evidence"], json!([record]));
    assert_eq!(caught["evidence"], json!([]));

    let baseline = format!("printf '%s\n' '{record}'\ntest \"$(cat rule.rs)\" = reject\n");
    assert_verdict(run(&baseline), 4, "baseline_failed");
    record.route = HistoryRoute::UnpinnedRandom { observed_seed: 42 };
    let random = assert_verdict(run(&mutant_only(&record)), 2, "unattributed_failure");
    assert_eq!(random["routed_evidence"], json!([record]));
}
