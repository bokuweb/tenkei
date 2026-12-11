use std::{
    cell::{Cell, RefCell},
    future::{Future, pending, poll_fn},
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};
use tenkei::{
    runtime::{RunReport, RunStop, Runtime},
    schedule::{ControlError, TieBreak},
};

#[test]
fn waits_remain_pending_behind_the_clock_cut() {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let clock = runtime.clock();
    let mut wait = pin!(clock.sleep(7).unwrap());
    let mut context = Context::from_waker(Waker::noop());

    assert!(wait.as_mut().poll(&mut context).is_pending());
    assert_eq!(runtime.run_ready(5).stop, RunStop::Waiting);
    assert_eq!(clock.now(), 0);
    assert_eq!(
        runtime.run_until(6, 5).unwrap().stop,
        RunStop::ReachedHorizon
    );
    assert!(wait.as_mut().poll(&mut context).is_pending());
    assert_eq!(clock.now(), 6);

    assert_eq!(runtime.run_until(7, 5).unwrap().turns, 1);
    assert!(wait.as_mut().poll(&mut context).is_ready());
    assert_eq!(runtime.run_until(6, 5), Err(ControlError::ClockReversal));
    assert!(matches!(clock.sleep(u64::MAX), Err(ControlError::Overflow)));
}

#[test]
fn completing_the_request_or_expiring_the_lease_cancels_the_loser() {
    for (tie_break, request_at, lease_at, expected) in [
        (TieBreak::Fifo, 3, 8, "saved"),
        (TieBreak::Fifo, 8, 3, "expired"),
        (TieBreak::Fifo, 3, 3, "saved"),
        (TieBreak::Seeded(0), 3, 3, "expired"),
    ] {
        let mut runtime = Runtime::new(tie_break);
        let clock = runtime.clock();
        let receipt = Rc::new(Cell::new(None));
        runtime
            .spawn({
                let clock = clock.clone();
                let receipt = receipt.clone();
                async move {
                    let mut request = pin!(clock.deliver(request_at, "saved").unwrap());
                    let mut expiry = pin!(clock.deliver(lease_at, "expired").unwrap());
                    let result = poll_fn(|context| match request.as_mut().poll(context) {
                        Poll::Ready(value) => Poll::Ready(value),
                        Poll::Pending => expiry.as_mut().poll(context),
                    })
                    .await;
                    receipt.set(Some(result));
                }
            })
            .unwrap();

        assert_eq!(runtime.run_ready(10).stop, RunStop::Waiting);
        assert_eq!(receipt.get(), None);
        assert_eq!(runtime.run(10).stop, RunStop::Idle);
        assert_eq!(receipt.get(), Some(expected));
        assert_eq!(clock.now(), request_at.min(lease_at));
    }
}

#[test]
fn equal_deadlines_follow_the_configured_order() {
    fn deliver_in_order(tie_break: TieBreak) -> Vec<&'static str> {
        let mut runtime = Runtime::new(tie_break);
        let clock = runtime.clock();
        let delivered = Rc::new(RefCell::new(vec![]));
        for (when, response) in [(7, "a"), (3, "first"), (7, "b"), (7, "c")] {
            let response = clock.deliver(when, response).unwrap();
            let delivered = delivered.clone();
            runtime
                .spawn(async move {
                    let response = response.await;
                    delivered.borrow_mut().push(response);
                })
                .unwrap();
        }
        assert_eq!(runtime.run(30).stop, RunStop::Idle);
        assert_eq!(clock.now(), 7);
        Rc::try_unwrap(delivered).unwrap().into_inner()
    }

    assert_eq!(deliver_in_order(TieBreak::Fifo), ["first", "a", "b", "c"]);
    let seeded = deliver_in_order(TieBreak::Seeded(0));
    assert_eq!(seeded[0], "first");
    assert_eq!(seeded, deliver_in_order(TieBreak::Seeded(0)));
    assert_ne!(seeded, deliver_in_order(TieBreak::Seeded(1)));
}

#[test]
fn unpolled_and_cancelled_waits_do_not_advance_the_automatic_clock() {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let clock = runtime.clock();
    let _unpolled = clock.sleep(100).unwrap();
    let scheduled = clock.sleep(50).unwrap();
    let task = runtime.spawn(scheduled).unwrap();

    assert_eq!(runtime.run_ready(4).stop, RunStop::Waiting);
    assert!(runtime.cancel(task));
    assert!(!runtime.cancel(task));
    assert_eq!(
        runtime.run(4),
        RunReport {
            turns: 0,
            stop: RunStop::Idle
        }
    );
    assert_eq!(clock.now(), 0);
}

#[test]
fn a_turn_limit_preserves_pending_work_for_the_next_drive() {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let clock = runtime.clock();
    let completed = Rc::new(Cell::new(false));

    runtime
        .spawn({
            let wait = clock.sleep(5).unwrap();
            let completed = completed.clone();
            async move {
                wait.await;
                completed.set(true);
            }
        })
        .unwrap();

    assert_eq!(
        runtime.run_until(12, 1).unwrap(),
        RunReport {
            turns: 1,
            stop: RunStop::TurnLimit
        }
    );
    assert_eq!(clock.now(), 0);
    assert_eq!(
        runtime.run_until(12, 1).unwrap(),
        RunReport {
            turns: 1,
            stop: RunStop::TurnLimit
        }
    );
    assert_eq!(clock.now(), 5);
    assert!(!completed.get());
    assert_eq!(
        runtime.run_until(12, 1).unwrap(),
        RunReport {
            turns: 1,
            stop: RunStop::ReachedHorizon
        }
    );
    assert!(completed.get());
    assert_eq!(clock.now(), 12);
}

#[test]
fn wake_signals_are_coalesced_and_stale_wakers_do_not_create_work() {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let waker = Rc::new(RefCell::new(None::<Waker>));
    let complete = Rc::new(Cell::new(false));
    runtime
        .spawn({
            let waker = waker.clone();
            let complete = complete.clone();
            poll_fn(move |context| {
                if complete.get() {
                    Poll::Ready(())
                } else {
                    *waker.borrow_mut() = Some(context.waker().clone());
                    Poll::Pending
                }
            })
        })
        .unwrap();

    assert_eq!(
        runtime.run(5),
        RunReport {
            turns: 1,
            stop: RunStop::Stalled
        }
    );
    let wake = waker.take().unwrap();
    wake.wake_by_ref();
    wake.wake_by_ref();
    assert_eq!(
        runtime.run(5),
        RunReport {
            turns: 1,
            stop: RunStop::Stalled
        }
    );
    complete.set(true);
    wake.wake_by_ref();
    assert_eq!(
        runtime.run(5),
        RunReport {
            turns: 1,
            stop: RunStop::Idle
        }
    );
    wake.wake();
    assert_eq!(
        runtime.run(5),
        RunReport {
            turns: 0,
            stop: RunStop::Idle
        }
    );
}

#[test]
fn a_self_waking_task_cannot_run_past_its_turn_limit() {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    runtime.spawn(pending()).unwrap();
    let task = runtime
        .spawn(poll_fn(|context| {
            context.waker().wake_by_ref();
            Poll::Pending
        }))
        .unwrap();

    assert_eq!(
        runtime.run(4),
        RunReport {
            turns: 4,
            stop: RunStop::TurnLimit
        }
    );
    assert_eq!(
        runtime.run(2),
        RunReport {
            turns: 2,
            stop: RunStop::TurnLimit
        }
    );
    assert!(runtime.cancel(task));
    assert_eq!(
        runtime.run(2),
        RunReport {
            turns: 0,
            stop: RunStop::Stalled
        }
    );
}

#[test]
fn oracle_checkpoint_uses_an_awaited_driver_response() {
    use serde_json::{Value, json};
    use tenkei::campaign::{AsyncDriver, Checkpoint, History, Observation, evaluate_async};

    struct TodoDriver(tenkei::runtime::Clock);

    impl AsyncDriver for TodoDriver {
        async fn drive(&mut self, command: &Value) -> Result<Observation, String> {
            let title = command.as_str().ok_or("expected a todo title")?;
            let write = self
                .0
                .deliver(7, json!({ "title": title }))
                .map_err(|error| error.to_string())?;
            Ok(Observation {
                value: write.await,
                reached: ["todo_saved".into()].into(),
            })
        }
    }

    let mut runtime = Runtime::new(TieBreak::Fifo);
    let clock = runtime.clock();
    let result = Rc::new(RefCell::new(None));
    runtime
        .spawn({
            let result = result.clone();
            async move {
                let history = History {
                    id: "save-todo".into(),
                    seed: None,
                    commands: vec![json!("milk")],
                };
                let model = |_: &[Value]| {
                    Ok(Some(vec![Checkpoint {
                        step: 0,
                        name: "todo_saved".into(),
                        expected: json!({ "title": "milk" }),
                    }]))
                };
                let setup = async || Ok(TodoDriver(clock.clone()));
                let evaluated = evaluate_async("todo.saved", &history, &model, &setup).await;
                *result.borrow_mut() = Some(evaluated.unwrap());
            }
        })
        .unwrap();

    assert_eq!(
        runtime.run_until(6, 10).unwrap().stop,
        RunStop::ReachedHorizon
    );
    assert!(result.borrow().is_none());
    assert_eq!(
        runtime.run_until(7, 10).unwrap().stop,
        RunStop::ReachedHorizon
    );
    let result = result.take().unwrap();
    assert_eq!(result.violation, None);
    assert_eq!(result.reach.get("todo_saved"), Some(&1));
}
