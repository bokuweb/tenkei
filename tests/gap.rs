#![cfg(unix)]

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "tenkei-gap-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mutant(file: &str, line: usize) -> Value {
    json!({
        "file": file,
        "package": "demo",
        "name": format!("change line {line}"),
        "span": { "start": {"line": line, "column": 1}, "end": {"line": line, "column": 2} },
        "replacement": "true",
        "genre": "FnValue",
    })
}

fn baseline(summary: &str) -> Value {
    json!({ "scenario": "Baseline", "summary": summary, "log_path": "log/baseline.log" })
}

fn outcome(mutant: &Value, summary: &str) -> Value {
    json!({
        "scenario": { "Mutant": mutant },
        "summary": summary,
        "log_path": "log/change.log",
        "diff_path": "diff/change.diff",
    })
}

fn run_fixture(mutants: &[Value], outcomes: &[Value], exit: i32) -> Output {
    let temp = TestDir::new();
    let cargo = temp.0.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test "$1" = mutants
test "$2" = --no-config
test "$3" = --output
test -d "$4"
test "$5" = --file=src/lib.rs
test "$6" = --file=src/model.rs
test "$#" = 6
mkdir -p "$4/mutants.out/log"
printf '%s\n' 'TENKEI_ORACLE_VIOLATION {"law":"example.state","checkpoint":"saved","path":"/status"}' > "$4/mutants.out/log/change.log"
cp "$TENKEI_GAP_FIXTURE/mutants.json" "$4/mutants.out/"
cp "$TENKEI_GAP_FIXTURE/outcomes.json" "$4/mutants.out/"
exit "$TENKEI_GAP_EXIT"
"#,
    )
    .unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        temp.0.join("mutants.json"),
        serde_json::to_vec(mutants).unwrap(),
    )
    .unwrap();
    fs::write(
        temp.0.join("outcomes.json"),
        serde_json::to_vec(&json!({ "cargo_mutants_version": "27.1.0", "outcomes": outcomes }))
            .unwrap(),
    )
    .unwrap();
    let path = env::join_paths(
        std::iter::once(temp.0.clone())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_tenkei"))
        .args([
            "gap",
            "--file",
            "src/lib.rs",
            "--file",
            "src/model.rs",
            "--output",
        ])
        .arg(temp.0.join("artifacts"))
        .env("PATH", path)
        .env("TENKEI_GAP_FIXTURE", &temp.0)
        .env("TENKEI_GAP_EXIT", exit.to_string())
        .output()
        .unwrap()
}

fn report(output: Output, exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn gap_preserves_survivors_and_caught_mutants_alongside_timeouts_and_unviable_mutants() {
    let mutants = [
        mutant("src/lib.rs", 8),
        mutant("src/lib.rs", 11),
        mutant("src/model.rs", 4),
        mutant("src/model.rs", 9),
    ];
    let result = run_fixture(
        &mutants,
        &[
            baseline("Success"),
            outcome(&mutants[3], "Timeout"),
            outcome(&mutants[0], "CaughtMutant"),
            outcome(&mutants[2], "Unviable"),
            outcome(&mutants[1], "MissedMutant"),
        ],
        3,
    );
    let report = report(result, 3);
    assert_eq!(report["status"], "timeout");
    assert_eq!(report["baseline"], "passed");
    assert_eq!(report["planned_mutants"], 4);
    let statuses: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["caught", "survived", "unviable", "timeout"]);
    assert_eq!(
        report["findings"][0]["evidence"],
        json!([{ "law": "example.state", "checkpoint": "saved", "path": "/status" }]),
    );
    assert_eq!(report["findings"][1]["evidence"], json!([]));
}

#[test]
fn gap_distinguishes_baseline_failure_and_absence_of_usable_mutants() {
    let mutant = mutant("src/lib.rs", 3);
    let result = run_fixture(std::slice::from_ref(&mutant), &[baseline("Failure")], 4);
    let failed = report(result, 4);
    assert_eq!(failed["status"], "baseline_failed");
    assert_eq!(failed["baseline"], "failed");
    assert_eq!(failed["findings"], json!([]));

    let result = run_fixture(
        std::slice::from_ref(&mutant),
        &[baseline("Success"), outcome(&mutant, "Unviable")],
        0,
    );
    assert_eq!(report(result, 5)["status"], "no_viable_mutants");
    assert_eq!(report(run_fixture(&[], &[], 0), 5)["status"], "no_mutants");
}

#[test]
fn gap_rejects_unowned_incomplete_and_infrastructure_results() {
    let owned = mutant("src/lib.rs", 3);
    let unowned = mutant("src/other.rs", 3);
    for (result, message) in [
        (
            run_fixture(&[unowned], &[], 0),
            "outside the declared ownership",
        ),
        (
            run_fixture(&[owned], &[baseline("Success")], 0),
            "do not cover the planned mutants",
        ),
        (run_fixture(&[], &[], 70), "cargo mutants failed to run"),
    ] {
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains(message));
        assert!(result.stdout.is_empty());
    }
}
