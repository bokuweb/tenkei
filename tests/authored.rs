#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use serde_json::{Value, json};
use tenkei::{
    evidence::{
        EvidenceKind, LawEvidence, ObservationEvidence, ObservationRoute, RoutedLawEvidence,
    },
    registry::HistoryRoute,
};

fn observation_record(test: &str, observations: &[Value]) -> String {
    let record = ObservationEvidence::new(
        ObservationRoute {
            law: "todo.unique_ids".into(),
            test: test.into(),
            route: HistoryRoute::FixedHistory { id: "saved".into() },
        },
        observations,
    )
    .unwrap();
    serde_json::to_string(&record).unwrap()
}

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
    assert!(report.get("observation_diagnostic").is_none());
    assert!(!root.path().join("report/baseline-replay").exists());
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
fn observes_a_real_rust_patch_without_claiming_detection_or_exposing_values() {
    let fixture = fixture(&format!(
        r#"set -eu
test ! -e clean-marker
touch clean-marker
"${{RUSTC:-rustc}}" -o observer rule.rs
case "$(./observer)" in
  original-payload) record='{original}' ;;
  mutated-payload) record='{mutated}' ;;
  *) exit 2 ;;
esac
printf '%s\n' "$record" >>"$TENKEI_ORACLE_OBSERVATIONS_FILE"
"#,
        original = observation_record("observe_result", &[json!("original-payload")]),
        mutated = observation_record("observe_result", &[json!("mutated-payload")]),
    ));
    let root = fixture.path();
    fs::write(
        root.join("rule.rs"),
        "fn main() { println!(\"original-payload\"); }\n",
    )
    .unwrap();
    git(root, &["add", "rule.rs"]);
    git(
        root,
        &[
            "-c",
            "user.name=Tenkei Test",
            "-c",
            "user.email=tenkei-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "actual Rust fixture",
        ],
    );
    fs::write(root.join("mutation.patch"), "diff --git a/rule.rs b/rule.rs\n--- a/rule.rs\n+++ b/rule.rs\n@@ -1 +1 @@\n-fn main() { println!(\"original-payload\"); }\n+fn main() { println!(\"mutated-payload\"); }\n").unwrap();
    let output = invoke(
        root,
        &[
            "--patch",
            "mutation.patch",
            "--law",
            "todo.unique_ids",
            "--observe",
        ],
        "10000",
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("payload"));
    let report = assert_verdict(output, 1, "survived");
    let diagnostic = &report["observation_diagnostic"];
    assert_eq!(diagnostic["classification"], "not_judged");
    assert_eq!(diagnostic["routes"][0]["key"]["test"], "observe_result");
    for dir in ["baseline", "baseline-replay", "mutant"] {
        let capture =
            fs::read_to_string(root.join("report").join(dir).join("observations.ndjson")).unwrap();
        assert!(!capture.contains("payload"));
        assert_eq!(capture.lines().count(), 1);
    }
}

#[test]
fn distinguishes_observed_equality_from_incomparable_routes_and_duplicate_captures() {
    let observation = observation_record("observe_result", &[json!({"status": "ready"})]);
    let other_test = observation_record("other_test", &[json!({"status": "ready"})]);
    let root = fixture(&format!(
        r#"set -eu
test ! -e clean-marker
touch clean-marker
mutant="$(cat rule.rs)"
if [ "$mutant" = fifo ]; then
  mkfifo "$TENKEI_ORACLE_OBSERVATIONS_FILE"
  exit 0
fi
case "$mutant" in
    reject|equivalent) printf '%s\n' '{observation}' ;;
    incomparable) printf '%s\n' '{other_test}' ;;
    duplicate) printf '%s\n' '{observation}' '{observation}' ;;
    truncated) printf '%s' '{observation}' ;;
esac >>"$TENKEI_ORACLE_OBSERVATIONS_FILE"
"#,
    ));
    let output = catalog(
        root.path(),
        &[(
            "observations.json",
            json!([
                catalog_entry("equivalent", "rule.rs", "reject", "equivalent"),
                catalog_entry("incomparable", "rule.rs", "reject", "incomparable"),
                catalog_entry("duplicate", "rule.rs", "reject", "duplicate"),
                catalog_entry("truncated", "rule.rs", "reject", "truncated"),
                catalog_entry("fifo", "rule.rs", "reject", "fifo"),
            ]),
        )],
        &["--observe"],
    );
    let report = assert_verdict(output, 1, "survived");
    let mutants = report["mutants"].as_array().unwrap();
    assert_eq!(mutants.len(), 5);
    for (mutant, classification) in mutants.iter().zip([
        "not_observed",
        "missing",
        "indeterminate",
        "indeterminate",
        "indeterminate",
    ]) {
        assert_eq!(mutant["verdict"], "survived");
        assert_eq!(
            mutant["observation_diagnostic"]["classification"],
            classification
        );
    }
}

#[test]
fn an_unstable_clean_observation_provides_no_comparison() {
    let first = observation_record("observe_result", &[json!(1)]);
    let second = observation_record("observe_result", &[json!(2)]);
    let empty = ObservationEvidence::new(
        ObservationRoute {
            law: "todo.unique_ids".into(),
            test: "observe_result".into(),
            route: HistoryRoute::EnumeratedCase { index: 0 },
        },
        &[],
    );
    assert!(empty.is_err());

    let root = fixture(&format!(
        r#"if [ "$(basename "$PWD")" = baseline-replay ]; then
    printf '%s\n' '{second}'
else
    printf '%s\n' '{first}'
fi >>"$TENKEI_ORACLE_OBSERVATIONS_FILE"
"#,
    ));
    fs::write(root.path().join("mutation.json"), replacement().to_string()).unwrap();
    let output = invoke(
        root.path(),
        &["--mutation", "mutation.json", "--observe"],
        "5000",
    );
    let report = assert_verdict(output, 1, "survived");
    assert_eq!(
        report["observation_diagnostic"]["classification"],
        "indeterminate"
    );
    assert_eq!(
        report["observation_diagnostic"]["routes"][0]["classification"],
        "indeterminate"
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

fn catalog_entry(id: &str, source: &str, find: &str, replace: &str) -> Value {
    json!({
        "id": id, "source": source, "find": find, "replace": replace,
        "intent": "exercise original behavior", "author": "reviewer"
    })
}

fn catalog(root: &Path, files: &[(&str, Value)], extra_flags: &[&str]) -> Output {
    let directory = root.join("catalog");
    fs::create_dir(&directory).unwrap();
    for (file, entries) in files {
        fs::write(directory.join(file), entries.to_string()).unwrap();
    }
    let mut flags = vec!["--catalog", "catalog", "--law", "todo.unique_ids"];
    flags.extend(extra_flags);
    invoke(root, &flags, "5000")
}

#[test]
fn authored_catalog_runs_applicable_mutants_in_fresh_checkouts_and_reports_stale_entries() {
    let root = fixture(
        r#"
if [ -f run-count ]; then exit 88; fi
touch run-count
printf '%s/%s\n' "$(cat rule.rs)" "$(cat second.rs)"
if [ "$(cat rule.rs)" = accept ]; then
    [ "$(cat second.rs)" = on ] || exit 87
    printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
    exit 1
fi
test "$(cat rule.rs)" = reject
"#,
    );
    let output = catalog(
        root.path(),
        &[
            ("z.json", catalog_entry("repeated", "rule.rs", "e", "u")),
            (
                "a.json",
                json!([
                    catalog_entry("review/duplicate", "rule.rs", "reject", "accept"),
                    catalog_entry("survivor", "second.rs", "on", "off"),
                    catalog_entry("stale", "second.rs", "missing text", "off")
                ]),
            ),
            ("ignored.txt", json!("not an entry")),
        ],
        &[],
    );
    let report = assert_verdict(output, 1, "survived");
    assert_eq!(report["baseline"], "passed");
    assert_eq!(report["baseline_logs"], "baseline");
    let results = report["mutants"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    assert_eq!(results[0]["id"], "review/duplicate");
    assert_eq!(results[0]["catalog_file"], "a.json");
    assert_eq!(results[0]["intent"], "exercise original behavior");
    assert_eq!(results[0]["author"], "reviewer");
    assert_eq!(results[0]["source"], "rule.rs");
    assert_eq!(
        results[0]["site"],
        json!({"line":1,"end_line":1,"position":0})
    );
    assert_eq!(results[0]["verdict"], "caught");
    assert_eq!(results[0]["evidence"][0]["checkpoint"], "duplicate");
    assert_eq!(results[1]["verdict"], "survived");
    assert_eq!(results[2]["verdict"], "does_not_apply");
    assert_eq!(results[2]["reason"], "fragment_missing");
    assert_eq!(results[3]["reason"], "fragment_repeated");
    assert!(results[2].get("logs").is_none());
    for (logs, expected) in [
        ("baseline", "reject/on\n"),
        ("mutants/000001", "accept/on\n"),
        ("mutants/000002", "reject/off\n"),
    ] {
        let log =
            fs::read_to_string(root.path().join("report").join(logs).join("stdout.log")).unwrap();
        assert!(log.starts_with(expected), "{log}");
    }
    assert_eq!(results[0]["logs"], "mutants/000001");
    let saved: Value =
        serde_json::from_reader(fs::File::open(root.path().join("report/report.json")).unwrap())
            .unwrap();
    assert_eq!(saved, report);
    assert_eq!(
        fs::read_to_string(root.path().join("rule.rs")).unwrap(),
        "locally edited\n"
    );
    assert!(!root.path().join("run-count").exists());
}

#[test]
fn catalog_validation_precedes_reporting_or_command_execution() {
    for (catalog_files, diagnostic) in [
        (
            vec![
                (
                    "a.json",
                    catalog_entry("same", "rule.rs", "reject", "accept"),
                ),
                ("b.json", catalog_entry("same", "second.rs", "on", "off")),
            ],
            "duplicate authored mutant id",
        ),
        (
            vec![("bad.json", json!({"id": "missing fields"}))],
            "invalid authored catalog entry",
        ),
        (
            vec![(
                "unknown.json",
                catalog_entry("foreign", "check.sh", "exit", "yes"),
            )],
            "not owned",
        ),
    ] {
        let root = fixture("exit 0\n");
        let output = catalog(root.path(), &catalog_files, &[]);
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
        assert!(!root.path().join("report").exists());
    }
}

#[test]
fn catalog_reports_skipped_and_failed_baselines_without_judging_applicable_mutants() {
    let stale = catalog_entry("repeated", "rule.rs", "not present", "accept");
    let applicable = catalog_entry("valid", "rule.rs", "reject", "accept");
    let root = fixture("exit 91\n");
    let output = catalog(root.path(), &[("stale.json", stale.clone())], &[]);
    let report = assert_verdict(output, 1, "does_not_apply");
    assert_eq!(report["baseline"], "not_run");
    assert!(!root.path().join("report/baseline").exists());

    let root = fixture("exit 91\n");
    let output = catalog(
        root.path(),
        &[("cases.json", json!([applicable, stale]))],
        &[],
    );
    let report = assert_verdict(output, 4, "baseline_failed");
    assert_eq!(report["baseline"], "failed");
    assert_eq!(report["mutants"][0]["verdict"], "baseline_failed");
    assert_eq!(report["mutants"][1]["verdict"], "does_not_apply");
    assert!(!root.path().join("report/mutants").exists());
}

#[test]
fn authored_catalog_preserves_routed_evidence_in_strict_mode() {
    let routed = RoutedLawEvidence {
        test: "rejects_duplicate".into(),
        route: HistoryRoute::FixedSeed { seed: 42 },
        kind: EvidenceKind::Behavior,
        witness: LawEvidence {
            law: "todo.unique_ids".into(),
            checkpoint: "duplicate".into(),
            path: "/status".into(),
        },
    };
    let root = fixture(&format!(
        "test \"$RUST_TEST_NOCAPTURE\" = 1 || exit 91\nif [ \"$(cat rule.rs)\" = reject ]; then exit 0; fi\nprintf '%s\\n' '{routed}'\nexit 1\n"
    ));
    let report = assert_verdict(
        catalog(
            root.path(),
            &[(
                "valid.json",
                catalog_entry("valid", "rule.rs", "reject", "accept"),
            )],
            &["--require-reproducible"],
        ),
        0,
        "caught",
    );
    assert_eq!(report["mutants"][0]["routed_evidence"], json!([routed]));
}

#[test]
fn a_catalog_reports_per_mutant_runner_errors_without_discarding_other_results() {
    let root = fixture(
        r#"
if [ "$(cat rule.rs)" = accept ]; then
    printf '%s\n' 'TENKEI_ORACLE_VIOLATION {malformed'
    exit 1
fi
if [ "$(cat second.rs)" = off ]; then
    printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
    exit 1
fi
exit 0
"#,
    );
    let report = assert_verdict(
        catalog(
            root.path(),
            &[(
                "review.json",
                json!([
                    catalog_entry("broken-test", "rule.rs", "reject", "accept"),
                    catalog_entry("detectable", "second.rs", "on", "off")
                ]),
            )],
            &[],
        ),
        2,
        "unattributed_failure",
    );
    assert_eq!(report["mutants"][0]["verdict"], "unattributed_failure");
    assert!(
        report["mutants"][0]["diagnostic"]
            .as_str()
            .unwrap()
            .contains("line 1")
    );
    assert_eq!(report["mutants"][1]["verdict"], "caught");
}

#[test]
fn catalog_retains_results_when_a_test_leaves_a_restricted_directory() {
    use std::os::unix::fs::PermissionsExt;

    let root = fixture(
        r#"
if [ "$(cat rule.rs)" = accept ]; then
    mkdir private
    touch private/data
    chmod 000 private
    printf '%s\n' "$PWD/private"
    printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"todo.unique_ids","checkpoint":"duplicate","path":"/status"}'
    exit 1
fi
exit 0
"#,
    );
    let output = catalog(
        root.path(),
        &[(
            "cases.json",
            json!([
                catalog_entry("restricted", "rule.rs", "reject", "accept"),
                catalog_entry("next", "second.rs", "on", "off")
            ]),
        )],
        &[],
    );
    let first_log = root.path().join("report/mutants/000001/stdout.log");
    let log = fs::read_to_string(first_log).unwrap();
    let restricted = Path::new(log.lines().next().unwrap());
    if restricted.exists() {
        // Let the regression leave no temporary state even on an unprivileged host.
        fs::set_permissions(restricted, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(restricted.parent().unwrap().parent().unwrap()).unwrap();
    }
    let report = assert_verdict(output, 1, "survived");
    assert_eq!(report["mutants"][0]["verdict"], "caught");
    assert_eq!(report["mutants"][1]["verdict"], "survived");
    assert!(root.path().join("report/report.json").is_file());
}
