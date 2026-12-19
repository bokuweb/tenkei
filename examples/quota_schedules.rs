use std::future::ready;
use tenkei::{
    runtime::{Runtime, explore_queues},
    schedule::TieBreak,
};

fn main() {
    let (steps, count): ([&[&str]; 2], _) =
        match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
            [] => ([&["read", "commit"]; 2], 6),
            [flag] if flag == "--outbox" => ([&["commit", "receive", "ack"], &["crash"]], 4),
            [flag] if flag == "--leases" => (
                [&["receive", "ack"], &["expire", "claim", "receive", "ack"]],
                15,
            ),
            [flag] if flag == "--renewals" => (
                [
                    &["renew", "repeat", "older"],
                    &["expire", "claim", "complete"],
                ],
                20,
            ),
            [flag] if flag == "--clocks" => ([&["sample", "apply"], &["tick"]], 3),
            [flag] if flag == "--recovery" => ([&["sample", "apply"], &["pause", "resume"]], 6),
            _ => {
                panic!("usage: quota_schedules [--outbox|--leases|--renewals|--clocks|--recovery]")
            }
        };
    let mut orders = Vec::new();
    let runs = explore_queues::<()>(count, |queue| {
        let mut runtime = Runtime::new(TieBreak::Fifo);
        for (actor, actions) in ["A", "B"].into_iter().zip(steps) {
            for step in actions {
                runtime
                    .spawn(queue.schedule(actor, &format!("{actor}.{step}"), ready(())))
                    .unwrap();
            }
        }
        let report = runtime.run_queued(queue, 20);
        orders.push(queue.released());
        Ok(report)
    })
    .unwrap();
    assert_eq!(runs, count);
    println!("{}", serde_json::to_string(&orders).unwrap());
}
