use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    future::{Future, poll_fn},
    pin::pin,
    task::{Context, Poll, Waker},
};

use serde_json::{Value, json};
use tenkei::campaign::{
    AsyncDriver, CampaignError, Checkpoint, DeterminismError, Evaluation, ExecutionError, History,
    ModelPlan, Observation, ReplayArtifact, ReplayHistory, Witness, calibrate_async,
    evaluate_async, evaluate_with_async_model, replay_async, run_campaign_async, shrink_async,
    verify_determinism, verify_determinism_async,
};

const LAW: &str = "todo.save";

fn history() -> History {
    History {
        id: "save and read".into(),
        seed: None,
        commands: vec![json!("start"), json!("save"), json!("read")],
    }
}

fn model(_: &[Value]) -> ModelPlan {
    Ok(Some(vec![
        Checkpoint {
            step: 1,
            name: "save".into(),
            expected: json!("saved"),
        },
        Checkpoint {
            step: 2,
            name: "read".into(),
            expected: json!("saved"),
        },
    ]))
}

async fn suspend_once() {
    let mut suspended = false;
    poll_fn(|cx| {
        if suspended {
            Poll::Ready(())
        } else {
            suspended = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

fn poll_to_completion<F: Future>(future: F) -> (F::Output, usize) {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    for pending in 0..64 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return (output, pending);
        }
    }
    panic!("test future did not complete after its expected yields")
}

struct Todo {
    start: Value,
    fail_save: bool,
    fail_read: bool,
    reads: usize,
}

impl Todo {
    async fn open(start: Value, fail_save: bool, fail_read: bool) -> Result<Self, String> {
        suspend_once().await;
        Ok(Self {
            start,
            fail_save,
            fail_read,
            reads: 0,
        })
    }
}

impl AsyncDriver for Todo {
    async fn drive(&mut self, command: &Value) -> Result<Observation, String> {
        suspend_once().await;
        match command.as_str() {
            Some("start") => Ok(self.start.clone().into()),
            Some("noise") => Ok(json!("ignored").into()),
            Some("save") => Ok(if self.fail_save {
                json!("wrong").into()
            } else {
                Observation {
                    value: json!("saved"),
                    reached: BTreeSet::from(["saved".into()]),
                }
            }),
            Some("read") => {
                self.reads += 1;
                if self.fail_read {
                    Err(format!("read {} failed", self.reads))
                } else {
                    Ok(json!("saved").into())
                }
            }
            _ => Err("unexpected command".into()),
        }
    }
}

#[test]
fn async_campaign_awaits_factory_and_commands_and_counts_reach() {
    let expected = BTreeMap::from([("saved".into(), 2)]);
    let histories = [history(), history()];
    let factory = async || Todo::open(json!(null), false, false).await;
    let (report, pending) = poll_to_completion(run_campaign_async(
        LAW, &histories, &model, &factory, &expected,
    ));
    let report = report.unwrap();
    assert_eq!(report.histories, 2);
    assert_eq!(report.reach, expected);
    assert_eq!(pending, 8);
}

#[test]
fn async_calibration_and_replay_stop_before_a_later_driver_failure() {
    let history = history();
    let clean = async || Todo::open(json!(null), false, false).await;
    let mutant = async || Todo::open(json!(null), true, true).await;
    let witness = Witness {
        checkpoint: "save".into(),
        path: String::new(),
    };
    let (calibration, pending) = poll_to_completion(calibrate_async(
        LAW, &history, &witness, &model, &clean, &mutant,
    ));
    let violation = calibration.unwrap();
    assert_eq!(violation.mismatch.step, 1);
    assert_eq!(violation.witness(), witness);
    assert_eq!(pending, 7);

    let artifact = ReplayArtifact {
        law: LAW.into(),
        witness,
        original: history.clone(),
        reduced: history,
        shrink_attempts: 0,
    };
    let (replayed, _) = poll_to_completion(replay_async(
        &artifact,
        ReplayHistory::Reduced,
        &model,
        &mutant,
    ));
    assert_eq!(replayed.unwrap(), violation);
}

#[test]
fn async_execution_errors_keep_their_step_and_history() {
    let factory = async || Todo::open(json!(null), false, true).await;
    let (result, _) = poll_to_completion(run_campaign_async(
        LAW,
        &[history()],
        &model,
        &factory,
        &BTreeMap::new(),
    ));
    assert_eq!(
        result,
        Err(CampaignError::Execution {
            history: "save and read".into(),
            error: ExecutionError::DriverStep {
                step: 2,
                message: "read 1 failed".into(),
            },
        })
    );

    let setup_failure = async || Err::<Todo, _>("service unavailable".into());
    let (result, _) = poll_to_completion(evaluate_async(LAW, &history(), &model, &setup_failure));
    assert_eq!(
        result,
        Err(ExecutionError::DriverSetup {
            message: "service unavailable".into(),
        })
    );
}

#[test]
fn determinism_detects_unchecked_intermediate_observations() {
    let attempt = Cell::new(0);
    let factory = async || {
        let value = attempt.get();
        attempt.set(value + 1);
        Todo::open(json!(value), false, false).await
    };
    let (result, _) =
        poll_to_completion(verify_determinism_async(LAW, &history(), &model, &factory));
    assert_eq!(
        result,
        Err(DeterminismError::ObservationChanged {
            step: 0,
            first: Some(Box::new(json!(0).into())),
            second: Some(Box::new(json!(1).into())),
        })
    );

    let factory = async || Todo::open(json!(null), false, false).await;
    let (result, _) =
        poll_to_completion(verify_determinism_async(LAW, &history(), &model, &factory));
    assert_eq!(
        result,
        Ok(Evaluation {
            reach: BTreeMap::from([("saved".into(), 1)]),
            violation: None,
        })
    );
}

#[test]
fn determinism_checks_model_checkpoints_and_reach_membership() {
    let attempt = Cell::new(0);
    let model_changes = |commands: &[Value]| {
        let mut plan = model(commands)?.unwrap();
        if attempt.replace(1) != 0 {
            plan[0].name = "settled".into();
        }
        Ok(Some(plan))
    };
    let no_reach = || {
        Ok(|command: &Value| {
            Ok(if command == "start" {
                json!(null).into()
            } else {
                json!("saved").into()
            })
        })
    };
    assert_eq!(
        verify_determinism(LAW, &history(), &model_changes, &no_reach),
        Err(DeterminismError::PlanChanged { index: 0 })
    );

    let attempt = Cell::new(0);
    let reach_changes = || {
        let observed = attempt.replace(1) == 0;
        Ok(move |command: &Value| {
            Ok(if command == "start" {
                Observation {
                    value: json!(null),
                    reached: if observed {
                        BTreeSet::from(["ready".into()])
                    } else {
                        BTreeSet::new()
                    },
                }
            } else {
                json!("saved").into()
            })
        })
    };
    assert!(matches!(
        verify_determinism(LAW, &history(), &model, &reach_changes),
        Err(DeterminismError::ObservationChanged { step: 0, .. })
    ));
}

#[test]
fn async_model_and_driver_can_borrow_commands_across_suspension() {
    let factory = async || {
        Ok(async |command: &Value| {
            suspend_once().await;
            Ok(command.clone().into())
        })
    };
    let finish = async |commands: &[Value]| {
        suspend_once().await;
        Ok(commands
            .iter()
            .position(|command| command == "read")
            .map(|step| {
                vec![Checkpoint {
                    step,
                    name: "read".into(),
                    expected: json!("read"),
                }]
            }))
    };
    let (result, pending) = poll_to_completion(evaluate_with_async_model(
        LAW,
        &history(),
        &finish,
        &factory,
    ));
    assert!(result.unwrap().violation.is_none());
    assert_eq!(pending, 4);
}

#[test]
fn async_shrink_removes_actions_and_replays_the_same_checkpoint() {
    let history = History {
        id: "noisy save".into(),
        seed: Some(9),
        commands: vec![json!("start"), json!("noise"), json!("save"), json!("read")],
    };
    let factory = async || Todo::open(json!(null), true, true).await;
    let model = |commands: &[Value]| {
        if !commands.first().is_some_and(|command| command == "start") {
            return Ok(None);
        }
        Ok(commands
            .iter()
            .position(|command| command == "save")
            .map(|step| {
                vec![Checkpoint {
                    step,
                    name: "save".into(),
                    expected: json!("saved"),
                }]
            }))
    };

    let (artifact, pending) =
        poll_to_completion(shrink_async(LAW, history.clone(), &model, &factory, 20));
    let artifact = artifact.unwrap();
    assert!(pending > 3);
    assert!(artifact.shrink_attempts <= 20);
    assert_eq!(artifact.original, history);
    assert_eq!(
        artifact.reduced.commands,
        vec![json!("start"), json!("save")]
    );
    assert_eq!(artifact.reduced.seed, Some(9));

    let (reproduced, _) = poll_to_completion(replay_async(
        &artifact,
        ReplayHistory::Reduced,
        &model,
        &factory,
    ));
    let reproduced = reproduced.unwrap();
    assert_eq!(reproduced.witness(), artifact.witness);
    assert_eq!(reproduced.mismatch.step, 1);
}

#[test]
fn async_trace_calibration_drives_the_clean_history_once() {
    use tenkei::campaign::calibrate_trace_async;

    let setups = Cell::new(0);
    let factory = async || {
        setups.set(setups.get() + 1);
        Todo::open(json!(null), false, false).await
    };
    let witness = Witness {
        checkpoint: "read".into(),
        path: String::new(),
    };
    let (result, pending) = poll_to_completion(calibrate_trace_async(
        LAW,
        &history(),
        &witness,
        &model,
        &factory,
        |trace, _| {
            let mut corrupted = trace.to_vec();
            corrupted[2] = json!("missing");
            Ok(Some(corrupted))
        },
    ));
    assert_eq!(setups.get(), 1);
    assert_eq!(pending, 4);
    let result = result.unwrap();
    assert_eq!(result.violation.witness(), witness);
    assert_eq!(result.violation.mismatch.step, 2);
    assert_eq!(result.reach, BTreeMap::from([("saved".into(), 1)]));
}
