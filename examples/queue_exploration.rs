use std::{cell::Cell, future::ready, rc::Rc};
use tenkei::{
    runtime::{QueueSchedule, RunReport, RunStop, Runtime, explore_queues},
    schedule::TieBreak,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stock {
    revision: u64,
    remaining: u32,
}

const AVAILABLE: Stock = Stock {
    revision: 1,
    remaining: 1,
};
const SOLD_OUT: Stock = Stock {
    revision: 2,
    remaining: 0,
};

fn check(queue: &QueueSchedule, guard_revision: bool) -> Result<RunReport, Stock> {
    let mut runtime = Runtime::new(TieBreak::Fifo);
    let display = Rc::new(Cell::new(AVAILABLE));
    for (name, stock) in [("refresh", AVAILABLE), ("reserve", SOLD_OUT)] {
        let reply = queue.schedule(name, name, ready(stock));
        let display = Rc::clone(&display);
        runtime
            .spawn(async move {
                let update = reply.await;
                if !guard_revision || update.revision > display.get().revision {
                    display.set(update);
                }
            })
            .unwrap();
    }
    let report = runtime.run_queued(queue, 10);
    if report.stop == RunStop::Idle && display.get() != SOLD_OUT {
        return Err(display.get());
    }
    Ok(report)
}

fn main() {
    let fifo = QueueSchedule::new(vec![]);
    assert_eq!(check(&fifo, false).unwrap().stop, RunStop::Idle);

    let failure = explore_queues(2, |queue| check(queue, false)).unwrap_err();
    assert_eq!(failure.released, ["reserve", "refresh"]);
    println!(
        "Stale stock after {:?}. Replay with {:?}",
        failure.released, failure.choices
    );

    let replay = QueueSchedule::new(failure.choices);
    assert_eq!(check(&replay, false), Err(AVAILABLE));
    assert_eq!(replay.released(), failure.released);

    let runs = explore_queues(2, |queue| check(queue, true)).unwrap();
    assert_eq!(runs, 2);
    println!("The revision guard kept the item sold out in both orders.");
}
