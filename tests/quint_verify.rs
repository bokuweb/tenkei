#![cfg(not(target_arch = "wasm32"))]

use std::{fs, path::Path, time::Duration};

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
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("specs/todo.qnt");
    for bound in [0, 2] {
        assert!(matches!(
            runner
                .verify(&spec, verification("todo", "uniqueIds", bound))
                .unwrap(),
            VerificationOutcome::Verified,
        ));
    }
    assert!(matches!(
        runner.verify(&spec, verification("todo", "unknownInvariant", 2)),
        Err(QuintError::Verification { diagnostic, .. }) if diagnostic.contains("unknownInvariant"),
    ));

    let directory = tempfile::tempdir().unwrap();
    let spec = directory.path().join("todo.qnt");
    let source = include_str!("../specs/todo.qnt").trim_end();
    let module = source.strip_suffix('}').unwrap();
    let copy = format!("{module}  val alwaysEmpty = observation.todos.length() == 0\n}}\n");
    fs::write(&spec, copy).unwrap();
    fs::write(
        directory.path().join("todo_view.qnt"),
        include_str!("../specs/todo_view.qnt"),
    )
    .unwrap();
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
