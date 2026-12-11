#![cfg(not(target_arch = "wasm32"))]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::Duration,
};

use serde_json::json;
use tenkei::quint::{QuintError, Runner, Verification, VerificationOutcome};

#[test]
fn invalid_verification_requests_are_rejected_before_launch() {
    let runner = Runner::default();
    let spec = Path::new("unused.qnt");
    #[cfg(target_pointer_width = "64")]
    assert!(matches!(
        runner.verify(
            spec,
            verification("todo", "uniqueIds", 9_007_199_254_740_992)
        ),
        Err(QuintError::InvalidVerification),
    ));
    assert!(matches!(
        runner.verify(spec, verification("todo", "uniqueIds,other", 2)),
        Err(QuintError::InvalidIdentifier),
    ));
}

#[test]
#[ignore = "requires Quint 0.33.1 and Apalache with Java"]
fn verifies_a_bound_and_projects_an_actual_apalache_counterexample() {
    let runner = Runner {
        timeout: Some(Duration::from_secs(120)),
        ..Runner::default()
    };
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("specs/todo.qnt");
    for bound in [0, 2] {
        assert!(matches!(
            runner
                .verify(&original, verification("todo", "uniqueIds", bound))
                .unwrap(),
            VerificationOutcome::Verified,
        ));
    }
    assert!(matches!(
        runner.verify(&original, verification("todo", "unknownInvariant", 2)),
        Err(QuintError::Verification { diagnostic, .. }) if diagnostic.contains("unknownInvariant"),
    ));

    let directory = tempfile::tempdir().unwrap();
    let spec = falsified_todo(directory.path());
    let outcome = runner
        .verify(&spec, verification("todo", "alwaysEmpty", 2))
        .unwrap();
    let VerificationOutcome::Violated {
        counterexample: Some(counterexample),
    } = outcome
    else {
        panic!("expected a counterexample, got {outcome:?}");
    };
    assert_eq!(counterexample.itf["#meta"]["format"], "ITF");
    let preserved = counterexample.project().unwrap();
    assert_eq!(preserved[0].command["value"], json!({"tag": "UNIT"}));
    let steps = counterexample
        .project_with_unit_paths(&["/command/value"])
        .unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(
        tenkei::read_counterexample_trace(&counterexample.itf.to_string(), &["/command/value"])
            .unwrap(),
        steps,
    );
    assert_eq!(steps[0].command, json!({"tag":"Start","value":[]}));
    assert_eq!(steps[1].command["tag"], "Add");
    assert!(steps[1].command["value"]["id"].is_i64());
    assert_eq!(steps[1].expected["status"], "added");

    verify_cli_reports_apalache_results_with_distinct_exit_codes(&original, &spec);
}

#[test]
fn verify_cli_reports_option_errors_without_a_json_result() {
    for (args, message) in [
        (&[][..], "usage: tenkei verify"),
        (&["todo.qnt"][..], "requires --invariant"),
        (
            &["todo.qnt", "--invariant", "uniqueIds"][..],
            "requires --max-steps",
        ),
        (
            &["todo.qnt", "--invariant", "--max-steps", "0"][..],
            "missing value for --invariant",
        ),
        (
            &["todo.qnt", "--main", "todo", "--main", "other"][..],
            "duplicate verify option --main",
        ),
        (
            &["todo.qnt", "--unknown", "x"][..],
            "unknown verify option --unknown",
        ),
        (
            &["todo.qnt", "--invariant", "uniqueIds", "--max-steps", "-1"][..],
            "--max-steps must be a nonnegative integer",
        ),
        (
            &[
                "todo.qnt",
                "--invariant",
                "uniqueIds",
                "--max-steps",
                "0",
                "--timeout-ms",
                "0",
            ][..],
            "--timeout-ms must be a positive integer",
        ),
    ] {
        let result = verify_cli().args(args).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }
}

fn verify_cli_reports_apalache_results_with_distinct_exit_codes(original: &Path, falsified: &Path) {
    let run = |spec: &Path, invariant: &str| {
        verify_cli()
            .arg(spec)
            .args([
                "--main",
                "todo",
                "--init",
                "init",
                "--step",
                "step",
                "--invariant",
                invariant,
                "--max-steps",
                "2",
                "--timeout-ms",
                "120000",
            ])
            .output()
            .unwrap()
    };

    let success = verify_report(run(original, "uniqueIds"), 0);
    assert_eq!(success, json!({"status": "verified"}));

    let violation = verify_report(run(falsified, "alwaysEmpty"), 1);
    assert_eq!(violation["status"], "violated");
    let counterexample = &violation["counterexample"];
    assert_eq!(counterexample["#meta"]["format"], "ITF");
    let trace = tenkei::read_counterexample_trace(&counterexample.to_string(), &["/command/value"])
        .unwrap();
    assert_eq!(trace[0].command["tag"], "Start");
    assert_eq!(trace[1].expected["status"], "added");

    let failure = run(original, "unknownInvariant");
    assert_eq!(failure.status.code(), Some(2));
    assert!(failure.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("unknownInvariant"));
}

fn verify_cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tenkei"));
    command.arg("verify");
    command
}

fn verify_report(output: Output, code: i32) -> serde_json::Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn falsified_todo(directory: &Path) -> PathBuf {
    let spec = directory.join("todo.qnt");
    let source = include_str!("../specs/todo.qnt").trim_end();
    let module = source.strip_suffix('}').unwrap();
    let copy = format!("{module}  val alwaysEmpty = observation.todos.length() == 0\n}}\n");
    fs::write(&spec, copy).unwrap();
    fs::write(
        directory.join("todo_view.qnt"),
        include_str!("../specs/todo_view.qnt"),
    )
    .unwrap();
    spec
}

fn verification<'a>(main: &'a str, invariant: &'a str, max_steps: usize) -> Verification<'a> {
    Verification {
        main: Some(main),
        init: None,
        step: None,
        invariant,
        max_steps,
    }
}
