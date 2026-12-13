use std::{cell::RefCell, future::ready, rc::Rc};
use tenkei::{
    runtime::{QueueSchedule, QueueStop, RunReport, RunStop, Runtime, explore_queues},
    schedule::TieBreak,
};

fn releases(schedule: &QueueSchedule, turns: usize) -> Result<RunReport, ()> {
    let mut rt = Runtime::new(TieBreak::Fifo);
    for (queue, label) in [("A", "A1"), ("A", "A2"), ("B", "B1")] {
        rt.spawn(schedule.schedule(queue, label, ready(())))
            .unwrap();
    }
    Ok(rt.run_queued(schedule, turns))
}

#[test]
fn visits_each_fifo_interleaving_once() {
    let mut orders = Vec::new();
    let result = explore_queues::<()>(3, |schedule| {
        let report = releases(schedule, 20)?;
        orders.push(schedule.released());
        Ok(report)
    });
    assert_eq!(result, Ok(3));
    assert_eq!(
        orders,
        [["A1", "A2", "B1"], ["A1", "B1", "A2"], ["B1", "A1", "A2"],]
    );
}

fn reserve(schedule: &QueueSchedule, recheck: bool) -> Result<RunReport, Vec<&'static str>> {
    let mut rt = Runtime::new(TieBreak::Fifo);
    let receipts = Rc::new(RefCell::new(Vec::new()));
    let first = schedule.schedule("A", "reserve A", ready(()));
    rt.spawn({
        let receipts = receipts.clone();
        async move {
            first.await;
            if receipts.borrow().is_empty() {
                receipts.borrow_mut().push("A");
            }
        }
    })
    .unwrap();
    let read = schedule.schedule("B", "read B", ready(()));
    rt.spawn({
        let receipts = receipts.clone();
        let schedule = schedule.clone();
        async move {
            read.await;
            if receipts.borrow().is_empty() {
                schedule.schedule("B", "commit B", ready(())).await;
                if !recheck || receipts.borrow().is_empty() {
                    receipts.borrow_mut().push("B");
                }
            }
        }
    })
    .unwrap();
    let report = rt.run_queued(schedule, 20);
    if receipts.borrow().len() > 1 {
        return Err(receipts.take());
    }
    Ok(report)
}

#[test]
fn replays_an_oversell_when_a_second_commit_appears_during_execution() {
    let failure = explore_queues(3, |schedule| reserve(schedule, false)).unwrap_err();
    assert_eq!(failure.runs, 2);
    assert_eq!(failure.choices, [1, 0, 0]);
    assert_eq!(failure.released, ["read B", "reserve A", "commit B"]);
    assert_eq!(failure.reason, QueueStop::Violation(vec!["A", "B"]));
    let replay = QueueSchedule::new(failure.choices);
    assert_eq!(reserve(&replay, false), Err(vec!["A", "B"]));
    assert_eq!(replay.released(), failure.released);
    assert_eq!(explore_queues(3, |schedule| reserve(schedule, true)), Ok(3));
}

#[test]
fn rejects_unexplored_and_incomplete_schedules() {
    let zero = explore_queues::<()>(0, |_| unreachable!()).unwrap_err();
    assert_eq!(zero.runs, 0);
    assert_eq!(zero.reason, QueueStop::RunLimit);
    let limited = explore_queues(2, |s| releases(s, 20)).unwrap_err();
    assert_eq!(limited.runs, 2);
    assert_eq!(limited.reason, QueueStop::RunLimit);
    assert_eq!(limited.choices, [1]);
    let blocked = explore_queues(3, |s| releases(s, 1)).unwrap_err();
    assert_eq!(
        blocked.reason,
        QueueStop::Incomplete {
            stop: RunStop::TurnLimit,
            pending: 0
        }
    );
    let stalled = explore_queues::<()>(1, |schedule| {
        let mut rt = Runtime::new(TieBreak::Fifo);
        rt.spawn(schedule.schedule("A", "blocked", std::future::pending()))
            .unwrap();
        Ok(rt.run_queued(schedule, 10))
    })
    .unwrap_err();
    assert_eq!(stalled.released, ["blocked"]);
    assert_eq!(
        stalled.reason,
        QueueStop::Incomplete {
            stop: RunStop::Stalled,
            pending: 0
        }
    );
    let mut pending = None;
    let incomplete = explore_queues::<()>(1, |s| {
        pending = Some(s.schedule("A", "never run", ready(())));
        Ok(Runtime::new(TieBreak::Fifo).run(1))
    })
    .unwrap_err();
    assert_eq!(
        incomplete.reason,
        QueueStop::Incomplete {
            stop: RunStop::Idle,
            pending: 1
        }
    );
}

#[test]
fn empty_and_cancelled_queues_have_one_order() {
    assert_eq!(
        explore_queues::<()>(1, |s| {
            let mut rt = Runtime::new(TieBreak::Fifo);
            assert!(!s.release_one());
            drop(s.schedule("A", "cancelled", ready(())));
            Ok(rt.run_queued(s, 0))
        }),
        Ok(1)
    );
}

#[test]
fn detects_drift_even_when_the_queue_count_is_unchanged() {
    let mut round = 0;
    let failure = explore_queues::<()>(2, |s| {
        round += 1;
        let mut rt = Runtime::new(TieBreak::Fifo);
        let label = if round == 1 { "buy" } else { "cancel" };
        rt.spawn(s.schedule("A", label, ready(()))).unwrap();
        rt.spawn(s.schedule("B", "backup", ready(()))).unwrap();
        Ok(rt.run_queued(s, 10))
    })
    .unwrap_err();
    assert_eq!(failure.reason, QueueStop::Diverged { step: 0 });
}
