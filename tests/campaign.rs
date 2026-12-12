use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tenkei::campaign::{
    CalibrationError, CampaignError, Checkpoint, Driver, ExecutionError, History, ModelPlan,
    Observation, ReplayArtifact, ReplayError, ReplayHistory, Witness, calibrate, evaluate,
    forward_cut, replay, run_campaign, shrink,
};

const LAW: &str = "todo.unique_ids";

#[test]
fn ordered_observations_can_skip_and_repeat_but_cannot_rewind() {
    let snapshots = ["empty", "draft", "ready", "draft", "published"];
    let same = |allowed: &&str, observed: &&str| allowed.eq_ignore_ascii_case(observed);
    assert_eq!(forward_cut(&snapshots, &"READY", 0, same), Some(2));
    assert_eq!(forward_cut(&snapshots, &"ready", 2, same), Some(2));
    assert_eq!(forward_cut(&snapshots, &"draft", 2, same), Some(3));
    assert_eq!(forward_cut(&snapshots, &"empty", 2, same), None);
    assert_eq!(
        forward_cut(&snapshots, &"published", usize::MAX, same),
        None
    );
}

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

#[test]
fn detailed_shrink_retains_candidate_crashes_without_promoting_them() {
    use tenkei::campaign::{Failure, FailureFingerprint, shrink_failure};

    let history = history(
        "original",
        &["start", "noise", "insert", "inspect", "duplicate"],
    );
    let driver = || Ok(make_driver(Fault::CrashWithoutInspection));
    let legacy = shrink(LAW, history.clone(), &model, &driver, 100).unwrap();
    let result = shrink_failure(LAW, history, &model, &driver, 100).unwrap();

    assert_eq!(result.artifact.original, legacy.original);
    assert_eq!(result.artifact.reduced, legacy.reduced);
    assert_eq!(
        result.artifact.fingerprint,
        FailureFingerprint::Comparison {
            law: LAW.into(),
            witness: legacy.witness,
        }
    );
    assert!(matches!(
        result.original_failure,
        Failure::Comparison(violation) if violation.mismatch.step == 4
    ));
    assert!(matches!(
        result.reduced_failure,
        Failure::Comparison(violation) if violation.mismatch.step == 3
    ));
    assert!(result.non_reproducing.iter().any(|candidate| matches!(
        &candidate.failure, Failure::DriverStep { message, .. } if message == "requires inspection to run"
    )));
}

#[test]
fn detailed_replay_matches_error_message_and_stage_even_if_position_changes() {
    use tenkei::campaign::{
        Failure, FailureFingerprint, FailureReplayArtifact, FailureReplayError, replay_failure,
        shrink_failure,
    };

    let initial = history("driver step error", &["noise", "write", "read"]);
    let model = |commands: &[Value]| {
        Ok(commands
            .iter()
            .position(|command| command == "write")
            .map(|step| {
                vec![Checkpoint {
                    name: "write".into(),
                    step,
                    expected: json!("written"),
                }]
            }))
    };
    let failed_write = || {
        Ok(|command: &Value| {
            if command == "write" {
                Err("disconnected".into())
            } else {
                Ok(json!(null).into())
            }
        })
    };
    let result = shrink_failure(LAW, initial, &model, &failed_write, 20).unwrap();

    assert_eq!(result.artifact.reduced.commands, vec![json!("write")]);
    assert_eq!(
        result.original_failure,
        Failure::DriverStep {
            step: 1,
            message: "disconnected".into(),
        }
    );
    assert_eq!(
        result.artifact.fingerprint,
        FailureFingerprint::DriverStep {
            message: "disconnected".into(),
        }
    );
    let json = serde_json::to_string(&result.artifact).unwrap();
    let artifact: FailureReplayArtifact = serde_json::from_str(&json).unwrap();
    assert_eq!(
        replay_failure(&artifact, ReplayHistory::Reduced, &model, &failed_write),
        Ok(Failure::DriverStep {
            step: 0,
            message: "disconnected".into(),
        })
    );
    let failed_setup =
        || Err::<fn(&Value) -> Result<Observation, String>, _>("disconnected".into());
    assert_eq!(
        replay_failure(&artifact, ReplayHistory::Reduced, &model, &failed_setup),
        Err(FailureReplayError::WrongFailure(Box::new(
            Failure::DriverSetup {
                message: "disconnected".into(),
            }
        )))
    );
}

#[test]
fn detailed_shrink_records_a_setup_failure_even_without_reduction() {
    use tenkei::campaign::{Failure, FailureFingerprint, replay_failure, shrink_failure};

    let initial = history("setup failure", &["start", "insert", "duplicate"]);
    let setup =
        || Err::<fn(&Value) -> Result<Observation, String>, _>("service unavailable".into());
    let result = shrink_failure(LAW, initial.clone(), &model, &setup, 0).unwrap();

    assert_eq!(result.artifact.original, initial);
    assert_eq!(result.artifact.reduced, initial);
    assert_eq!(result.artifact.shrink_attempts, 0);
    assert_eq!(
        result.artifact.fingerprint,
        FailureFingerprint::DriverSetup {
            message: "service unavailable".into()
        }
    );
    assert_eq!(result.original_failure, result.reduced_failure);
    assert_eq!(
        replay_failure(&result.artifact, ReplayHistory::Reduced, &model, &setup),
        Ok(Failure::DriverSetup {
            message: "service unavailable".into()
        })
    );
    assert!(result.non_reproducing.is_empty());
}

#[test]
fn trace_calibration_keeps_real_reach_without_restarting_the_driver() {
    use std::cell::Cell;
    use tenkei::campaign::calibrate_trace;

    let commands = history(
        "corrupted trace",
        &["start", "inspect", "insert", "duplicate"],
    );
    let setups = Cell::new(0);
    let result = calibrate_trace(
        LAW,
        &commands,
        &witness(),
        &model,
        &|| {
            setups.set(setups.get() + 1);
            Ok(make_driver(Fault::None))
        },
        |trace, plan| {
            assert_eq!(plan[1].name, "duplicate status");
            assert_eq!(trace[3]["status"], "duplicate");
            let mut corrupted = trace.to_vec();
            corrupted[3]["status"] = json!("added");
            Ok(Some(corrupted))
        },
    )
    .unwrap();
    assert_eq!(setups.get(), 1);
    assert_eq!(result.violation.witness(), witness());
    assert_eq!(result.violation.mismatch.step, 3);
    assert_eq!(result.reach, BTreeMap::from([("duplicate path".into(), 1)]));
}

#[test]
fn failing_clean_run_never_calls_trace_corruption() {
    use tenkei::campaign::{TraceCalibrationError, calibrate_trace};

    let commands = history("bad baseline", &["start", "insert", "duplicate"]);
    let result = calibrate_trace(
        LAW,
        &commands,
        &witness(),
        &model,
        &|| Ok(make_driver(Fault::AcceptDuplicate)),
        |_, _| panic!("clean run must pass before corrupting its trace"),
    );
    assert!(matches!(
        result,
        Err(TraceCalibrationError::BaselineViolation(violation)) if violation.witness() == witness()
    ));
}
