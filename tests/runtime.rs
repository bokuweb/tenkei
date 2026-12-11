use std::{
    cell::{Cell, RefCell},
    future::{Future, pending, poll_fn, ready},
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};
use tenkei::{
    runtime::{QueueSchedule, RunReport, RunStop, Runtime},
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

#[test]
fn recorded_choices_release_fifo_across_and_within_queues() {
    let history = "[1,1,100]";
    let release = || {
        let choices = serde_json::from_str(history).unwrap();
        let schedule = QueueSchedule::new(choices);
        let mut runtime = Runtime::new(TieBreak::Fifo);
        let observed = Rc::new(RefCell::new(Vec::new()));
        assert!(!schedule.release_one());
        for (queue, label) in [
            ("stock", "stock1"),
            ("billing", "billing1"),
            ("stock", "stock2"),
            ("shipment", "shipment1"),
            ("billing", "billing2"),
        ] {
            let held = schedule.schedule(queue, label, ready(label));
            let observed = observed.clone();
            runtime
                .spawn(async move {
                    let value = held.await;
                    observed.borrow_mut().push(value.to_owned());
                })
                .unwrap();
        }
        assert_eq!(runtime.run_ready(20).stop, RunStop::Stalled);
        assert!(schedule.released().is_empty());
        assert!(observed.borrow().is_empty());
        assert_eq!(runtime.run_queued(&schedule, 20).stop, RunStop::Idle);
        assert_eq!(*observed.borrow(), schedule.released());
        schedule.released()
    };

    let first = release();
    assert_eq!(
        first,
        ["billing1", "shipment1", "stock1", "stock2", "billing2"]
    );
    assert_eq!(first, release());
}

#[test]
fn a_ready_io_failure_stays_invisible_until_its_queue_is_released() {
    let schedule = QueueSchedule::new(vec![1]);
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let producer_finished = Rc::new(Cell::new(false));
    let failure = schedule.schedule("store", "write", {
        let producer_finished = producer_finished.clone();
        async move {
            producer_finished.set(true);
            Err::<(), _>("write failed")
        }
    });
    let success = schedule.schedule("audit", "read", ready(Ok("found")));
    let observed = Rc::new(RefCell::new(Vec::new()));

    runtime
        .spawn({
            let observed = observed.clone();
            async move {
                let result = failure.await;
                observed.borrow_mut().push(result.map(|()| "written"));
            }
        })
        .unwrap();
    runtime
        .spawn({
            let observed = observed.clone();
            async move {
                let result = success.await;
                observed.borrow_mut().push(result);
            }
        })
        .unwrap();

    assert_eq!(runtime.run_ready(20).stop, RunStop::Stalled);
    assert!(producer_finished.get());
    assert!(observed.borrow().is_empty());
    assert!(schedule.release_one());
    assert_eq!(runtime.run_ready(20).stop, RunStop::Stalled);
    assert_eq!(*observed.borrow(), [Ok("found")]);
    assert!(schedule.release_one());
    assert_eq!(runtime.run_ready(20).stop, RunStop::Idle);
    assert_eq!(*observed.borrow(), [Ok("found"), Err("write failed")]);
}

#[test]
fn cancelling_registered_or_unpolled_io_preserves_unused_choices() {
    let schedule = QueueSchedule::new(vec![1]);
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let never_polled = schedule.schedule("early", "unpolled", pending::<()>());
    let cancel_task = runtime
        .spawn(schedule.schedule("early", "polled", pending::<()>()))
        .unwrap();
    runtime
        .spawn(schedule.schedule("stock", "first", ready(())))
        .unwrap();
    runtime
        .spawn(schedule.schedule("billing", "second", ready(())))
        .unwrap();

    assert_eq!(runtime.run_ready(20).stop, RunStop::Stalled);
    drop(never_polled);
    assert!(runtime.cancel(cancel_task));
    assert_eq!(runtime.run_queued(&schedule, 20).stop, RunStop::Idle);
    assert_eq!(schedule.released(), ["second", "first"]);
}

#[test]
fn each_queue_release_uses_a_turn_and_settles_new_io_between_releases() {
    let schedule = QueueSchedule::new(vec![0, 1]);
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let first = schedule.schedule("store", "write", ready(()));
    let second = schedule.schedule("store", "read", ready(()));
    runtime
        .spawn({
            let schedule = schedule.clone();
            async move {
                first.await;
                schedule.schedule("audit", "index", ready(())).await;
            }
        })
        .unwrap();
    runtime.spawn(second).unwrap();

    assert_eq!(runtime.run_queued(&schedule, 2).turns, 2);
    assert!(schedule.released().is_empty());
    assert_eq!(
        runtime.run_queued(&schedule, 1),
        RunReport {
            turns: 1,
            stop: RunStop::TurnLimit,
        }
    );
    assert_eq!(schedule.released(), ["write"]);
    assert_eq!(runtime.run_queued(&schedule, 20).stop, RunStop::Idle);
    assert_eq!(schedule.released(), ["write", "index", "read"]);
}

#[test]
fn a_producer_on_the_virtual_clock_can_complete_after_its_gate() {
    let schedule = QueueSchedule::new(Vec::new());
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let clock = runtime.clock();
    let received = Rc::new(Cell::new(None));
    let response = schedule.schedule("index", "save", clock.deliver(8, "saved").unwrap());
    runtime
        .spawn({
            let received = received.clone();
            async move {
                received.set(Some(response.await));
            }
        })
        .unwrap();

    assert_eq!(runtime.run_ready(10).stop, RunStop::Waiting);
    assert!(schedule.release_one());
    assert_eq!(
        runtime.run_until(7, 10).unwrap().stop,
        RunStop::ReachedHorizon
    );
    assert_eq!(received.get(), None);
    assert_eq!(runtime.run_queued(&schedule, 10).stop, RunStop::Idle);
    assert_eq!(received.get(), Some("saved"));
}

#[test]
fn waking_a_consumer_can_release_another_queue_without_reentrant_borrow() {
    use std::{sync::Arc, task::Wake};

    thread_local! {
        static SCHEDULE: RefCell<Option<QueueSchedule>> = const { RefCell::new(None) };
    }

    struct ReleaseAnother;
    impl Wake for ReleaseAnother {
        fn wake(self: Arc<Self>) {
            let schedule = SCHEDULE.with(|schedule| schedule.borrow().clone().unwrap());
            assert!(schedule.release_one());
        }
    }

    let schedule = QueueSchedule::new(Vec::new());
    SCHEDULE.with(|saved| *saved.borrow_mut() = Some(schedule.clone()));
    let mut first = pin!(schedule.schedule("store", "write", ready(())));
    let mut second = pin!(schedule.schedule("audit", "read", ready(())));
    let wake = Waker::from(Arc::new(ReleaseAnother));
    assert!(
        first
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending()
    );
    assert!(schedule.release_one());
    assert_eq!(schedule.released(), ["write", "read"]);
    assert!(
        second
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    );
    SCHEDULE.with(|saved| saved.take());
}

#[test]
fn an_explicit_cancellation_wakes_a_consumer_after_release() {
    let schedule = QueueSchedule::new(vec![]);
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let cancelled = Rc::new(Cell::new(false));
    let (held, cancel) = schedule.schedule_cancellable("storage", "save", pending::<()>());
    runtime
        .spawn({
            let cancelled = cancelled.clone();
            async move {
                cancelled.set(held.await.is_none());
            }
        })
        .unwrap();

    assert_eq!(runtime.run_queued(&schedule, 20).stop, RunStop::Stalled);
    assert_eq!(schedule.released(), ["save"]);
    assert!(cancel.cancel());
    assert_eq!(runtime.run_ready(20).stop, RunStop::Idle);
    assert!(cancelled.get());
    assert!(!cancel.cancel());
}
