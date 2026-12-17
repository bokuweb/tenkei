use std::future::ready;
use tenkei::{
    runtime::{Runtime, explore_queues},
    schedule::TieBreak,
};

fn main() {
    let mut orders = Vec::new();
    let runs = explore_queues::<()>(6, |queue| {
        let mut runtime = Runtime::new(TieBreak::Fifo);
        for actor in ["A", "B"] {
            for step in ["read", "commit"] {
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
    assert_eq!(runs, 6);
    println!("{}", serde_json::to_string(&orders).unwrap());
}
