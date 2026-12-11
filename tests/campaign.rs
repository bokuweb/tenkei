use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tenkei::campaign::{
    CalibrationError, CampaignError, Checkpoint, Driver, ExecutionError, History, ModelPlan,
    Observation, ReplayArtifact, ReplayError, ReplayHistory, Witness, calibrate, evaluate, replay,
    run_campaign, shrink,
};

const LAW: &str = "todo.unique_ids";

fn history(id: &str, commands: &[&str]) -> History {
    History {
        id: id.into(),
        seed: None,
        commands: commands.iter().map(|command| json!(command)).collect(),
    }
}

fn model(commands: &[Value]) -> ModelPlan {
    Ok(plan(commands))
}

fn plan(commands: &[Value]) -> Option<Vec<Checkpoint>> {
    let mut expected = Vec::new();
    let mut started = false;
    let mut inserted = false;
    for (step, command) in commands.iter().enumerate() {
        match command.as_str()? {
            "start" if step == 0 => started = true,
            "insert" if started && !inserted => inserted = true,
            "duplicate" if inserted => expected.push(Checkpoint {
                step,
                name: "duplicate status".into(),
                expected: json!({ "status": "duplicate" }),
            }),
            "inspect" if started => expected.push(Checkpoint {
                step,
                name: "inspection".into(),
                expected: json!({ "status": "ok" }),
            }),
            "noise" if started => {}
            _ => return None,
        }
    }
    (started && !expected.is_empty()).then_some(expected)
}

#[derive(Clone, Copy)]
enum Fault {
    None,
    AcceptDuplicate,
    WrongInspection,
    Crash,
    CrashWithoutInspection,
}

fn make_driver(fault: Fault) -> impl Driver {
    let mut inspected = false;
    move |command: &Value| {
        let status = match (fault, command.as_str()) {
            (Fault::Crash, Some("duplicate")) => return Err("driver crashed".into()),
            (Fault::CrashWithoutInspection, Some("duplicate")) if !inspected => {
                return Err("requires inspection to run".into());
            }
            (_, Some("inspect")) => {
                inspected = true;
                if matches!(fault, Fault::WrongInspection) {
                    "failed"
                } else {
                    "ok"
                }
            }
            (Fault::AcceptDuplicate | Fault::CrashWithoutInspection, Some("duplicate")) => "added",
            (_, Some("duplicate")) => "duplicate",
            _ => "ok",
        };
        let reached = if command == "duplicate" {
            BTreeSet::from(["duplicate path".into()])
        } else {
            BTreeSet::new()
        };
        Ok(Observation {
            value: json!({ "status": status }),
            reached,
        })
    }
}

fn witness() -> Witness {
    Witness {
        checkpoint: "duplicate status".into(),
        path: "/status".into(),
    }
}

#[test]
fn generated_and_fixed_histories_count_measured_reach() {
    let fixed = history("constructed", &["start", "insert", "duplicate"]);
    let generate = |seed| {
        let prefix = if seed % 2 == 0 { "noise" } else { "inspect" };
        history("unused", &["start", prefix, "insert", "duplicate"]).commands
    };
    let seeded = History::generated("seeded", 41, generate);
    assert_eq!(seeded, History::generated("seeded", 41, generate));
    assert_eq!(seeded.seed, Some(41));
    let histories = [fixed, seeded];
    let driver = || Ok(make_driver(Fault::None));
    let required = BTreeMap::from([("duplicate path".into(), 2)]);
    let report = run_campaign(LAW, &histories, &model, &driver, &required).unwrap();
    assert_eq!(report.histories, 2);
    assert_eq!(report.reach, required);

    let required = BTreeMap::from([("duplicate path".into(), 3), ("unseen".into(), 2)]);
    let error = run_campaign(LAW, &histories, &model, &driver, &required).unwrap_err();
    assert_eq!(
        error,
        CampaignError::InsufficientReach {
            report,
            missing: BTreeMap::from([("duplicate path".into(), 1), ("unseen".into(), 2)]),
        }
    );
}

#[test]
fn evaluation_reports_first_checkpoint_without_driving_later_commands() {
    let history = history("candidate", &["start", "inspect", "insert", "duplicate"]);
    let result = evaluate(LAW, &history, &model, &|| {
        Ok(make_driver(Fault::WrongInspection))
    })
    .unwrap();
    assert_eq!(result.reach, BTreeMap::new());
    let violation = result.violation.unwrap();
    assert_eq!(violation.checkpoint, "inspection");
    assert_eq!(violation.mismatch.step, 1);
    assert_eq!(violation.mismatch.law, LAW);
    assert_eq!(violation.mismatch.actual, Some(json!("failed")));
}

#[test]
fn calibration_requires_passing_baseline_and_the_named_violation() {
    let history = history("calibration", &["start", "inspect", "insert", "duplicate"]);
    let good = || Ok(make_driver(Fault::None));
    let bad = || Ok(make_driver(Fault::AcceptDuplicate));
    let crash = || Ok(make_driver(Fault::Crash));
    let wrong = || Ok(make_driver(Fault::WrongInspection));
    let target = witness();

    let violation = calibrate(LAW, &history, &target, &model, &good, &bad).unwrap();
    assert_eq!(violation.mismatch.step, 3);
    assert_eq!(violation.mismatch.actual, Some(json!("added")));
    assert_eq!(violation.mismatch.expected, Some(json!("duplicate")));
    assert!(matches!(
        calibrate(LAW, &history, &target, &model, &bad, &bad),
        Err(CalibrationError::BaselineViolation(_))
    ));
    assert_eq!(
        calibrate(LAW, &history, &target, &model, &good, &good),
        Err(CalibrationError::MutantPassed)
    );
    assert!(matches!(
        calibrate(LAW, &history, &target, &model, &good, &wrong),
        Err(CalibrationError::WrongWitness(violation)) if violation.checkpoint == "inspection"
    ));
    assert!(matches!(
        calibrate(LAW, &history, &target, &model, &good, &crash),
        Err(CalibrationError::MutantExecution(
            ExecutionError::DriverStep { step: 3, .. }
        ))
    ));
}

#[test]
fn shrink_recomputes_model_and_does_not_keep_an_unrelated_crash() {
    let original = History::generated("generated", u64::MAX, |_| {
        history(
            "unused",
            &[
                "start",
                "noise",
                "insert",
                "inspect",
                "noise",
                "duplicate",
                "noise",
            ],
        )
        .commands
    });
    let driver = || Ok(make_driver(Fault::CrashWithoutInspection));
    let artifact = shrink(LAW, original.clone(), &model, &driver, 100).unwrap();

    assert_eq!(artifact.original, original);
    assert_eq!(artifact.reduced.seed, Some(u64::MAX));
    assert_eq!(
        artifact.reduced.commands,
        history("minimum", &["start", "insert", "inspect", "duplicate"]).commands
    );
    assert_eq!(artifact.witness, witness());
    assert!(artifact.shrink_attempts <= 100);
    let serialized = serde_json::to_string(&artifact).unwrap();
    let artifact: ReplayArtifact = serde_json::from_str(&serialized).unwrap();
    assert_eq!(
        replay(&artifact, ReplayHistory::Original, &model, &driver)
            .unwrap()
            .mismatch
            .step,
        5
    );
    assert_eq!(
        replay(&artifact, ReplayHistory::Reduced, &model, &driver)
            .unwrap()
            .mismatch
            .step,
        3
    );
    assert_eq!(
        replay(&artifact, ReplayHistory::Reduced, &model, &|| Ok(
            make_driver(Fault::None)
        )),
        Err(ReplayError::Passed)
    );
    assert!(matches!(
        replay(&artifact, ReplayHistory::Reduced, &model, &|| Ok(make_driver(Fault::WrongInspection))),
        Err(ReplayError::WrongWitness(violation)) if violation.checkpoint == "inspection"
    ));
}

#[test]
fn shrink_with_zero_budget_retains_exact_original_history() {
    let original = history("budget", &["start", "insert", "noise", "duplicate"]);
    let artifact = shrink(
        LAW,
        original.clone(),
        &model,
        &|| Ok(make_driver(Fault::AcceptDuplicate)),
        0,
    )
    .unwrap();
    assert_eq!(artifact.shrink_attempts, 0);
    assert_eq!(artifact.original, original);
    assert_eq!(artifact.reduced, artifact.original);
}

#[test]
fn invalid_plans_and_driver_setup_cannot_pass_a_campaign() {
    let history = history("setup", &["start", "inspect"]);
    let driver = || Ok(make_driver(Fault::None));
    let no_checkpoints = |_: &[Value]| Ok(Some(Vec::new()));
    assert!(matches!(
        evaluate(LAW, &history, &no_checkpoints, &driver),
        Err(ExecutionError::InvalidPlan { .. })
    ));
    let missing_step = |_: &[Value]| {
        Ok(Some(vec![Checkpoint {
            step: 2,
            name: "missing step".into(),
            expected: Value::Null,
        }]))
    };
    assert!(matches!(
        evaluate(LAW, &history, &missing_step, &driver),
        Err(ExecutionError::InvalidPlan { .. })
    ));
    let setup = || {
        if history.commands.is_empty() {
            Ok(make_driver(Fault::None))
        } else {
            Err("service unavailable".into())
        }
    };
    assert!(matches!(
        run_campaign(
            LAW,
            std::slice::from_ref(&history),
            &model,
            &setup,
            &BTreeMap::new()
        ),
        Err(CampaignError::Execution {
            error: ExecutionError::DriverSetup { .. },
            ..
        })
    ));
}

#[test]
fn shrink_does_not_hide_a_model_execution_error() {
    let original = history("model error", &["start", "insert", "duplicate"]);
    let intermittent = |candidate: &[Value]| {
        if candidate.len() == 3 {
            model(candidate)
        } else {
            Err("Quint subprocess did not complete".into())
        }
    };
    assert!(matches!(
        shrink(
            LAW,
            original,
            &intermittent,
            &|| Ok(make_driver(Fault::AcceptDuplicate)),
            10
        ),
        Err(ReplayError::Execution(ExecutionError::Model { .. }))
    ));
}

#[test]
fn shrink_can_simplify_operands_without_changing_the_violation() {
    use tenkei::campaign::shrink_with;

    let original = History {
        id: "large negative".into(),
        seed: Some(8),
        commands: vec![json!(-128)],
    };
    let model = |commands: &[Value]| {
        Ok(commands.first().map(|_| {
            vec![Checkpoint {
                step: 0,
                name: "negative".into(),
                expected: json!({"negative": true}),
            }]
        }))
    };
    let driver =
        || Ok(|command: &Value| Ok(json!({"negative": command.as_i64().unwrap() < -200}).into()));
    let artifact = shrink_with(
        LAW,
        original,
        &model,
        &driver,
        20,
        |command| match command.as_i64() {
            Some(value) if value < -1 => vec![json!(value / 2)],
            _ => Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(artifact.reduced.commands, vec![json!(-1)]);
    assert_eq!(artifact.witness.path, "/negative");
}
