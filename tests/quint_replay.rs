#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;

use serde_json::json;
use tenkei::quint::{QuintError, Simulation, run_actions, run_test, run_test_file, simulate};

const SPEC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/specs/todo.qnt");

#[test]
fn test_selector_is_an_identifier_and_cannot_widen_the_match() {
    assert!(matches!(
        run_test("", "replay", "candidate.*"),
        Err(QuintError::InvalidIdentifier),
    ));
}

#[test]
#[ignore = "requires Quint 0.33.1, exercised by npm test"]
fn real_quint_runs_imported_specs_and_repeats_seeded_simulations() {
    let spec = Path::new(SPEC);
    let lifecycle = run_test_file(spec, "todo", "todoLifecycleTest").unwrap();
    assert_eq!(lifecycle[3].expected["status"], "duplicate");

    let steps = run_actions(spec, "todo", &["init".into(), "toggle(1)".into()]).unwrap();
    assert_eq!(steps[1].command, json!({"tag":"Toggle","value":1}));
    assert_eq!(steps[1].expected["status"], "missing");

    let simulate_once = || {
        simulate(
            spec,
            Simulation {
                main: Some("todo"),
                init: None,
                step: None,
                invariant: Some("uniqueIds"),
                seed: 1,
                max_samples: 24,
                max_steps: 12,
                traces: 4,
            },
        )
        .unwrap()
    };
    let generated = simulate_once();
    assert_eq!(generated.len(), 4);
    assert!(generated.iter().all(|history| {
        history
            .first()
            .is_some_and(|step| step.expected["status"] == "ready")
    }));
    assert_eq!(generated, simulate_once());
}

#[cfg(unix)]
#[test]
#[ignore = "requires Quint 0.33.1, exercised by npm test"]
fn imports_resolve_relative_to_a_linked_specification_path() {
    use std::{fs, os::unix::fs::symlink};

    let fixture = tempfile::tempdir().unwrap();
    let originals = fixture.path().join("originals");
    let specs = fixture.path().join("specs");
    fs::create_dir(&originals).unwrap();
    fs::create_dir(&specs).unwrap();
    let original = originals.join("todo.qnt");
    let spec = specs.join("todo.qnt");
    fs::write(&original, include_str!("../specs/todo.qnt")).unwrap();
    fs::write(
        specs.join("todo_view.qnt"),
        include_str!("../specs/todo_view.qnt"),
    )
    .unwrap();
    symlink(&original, &spec).unwrap();

    assert_eq!(
        run_test_file(&spec, "todo", "todoLifecycleTest")
            .unwrap()
            .len(),
        6
    );
    assert_eq!(
        run_actions(&spec, "todo", &["init".into(), "toggle(1)".into()]).unwrap()[1].expected["status"],
        "missing"
    );
    let generated = simulate(
        &spec,
        Simulation {
            main: Some("todo"),
            init: None,
            step: None,
            invariant: None,
            seed: 1,
            max_samples: 1,
            max_steps: 2,
            traces: 1,
        },
    )
    .unwrap();
    assert_eq!(generated.len(), 1);
}
