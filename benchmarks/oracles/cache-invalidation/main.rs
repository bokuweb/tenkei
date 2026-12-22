use quick_cache::sync::{Cache, GuardResult};
use serde_json::json;
use std::future::Future;
use std::io::{self, Write};
use std::pin::pin;
use std::task::{Context, Poll, Waker};

#[derive(Clone)]
struct ValueWeight;

impl quick_cache::Weighter<u64, u64> for ValueWeight {
    fn weight(&self, _: &u64, value: &u64) -> u64 {
        *value
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let replacement = match args.next().as_deref() {
        Some("overweight") => 1000,
        Some("normal") => 2,
        _ => panic!("expected overweight or normal"),
    };
    let split = match args.next().as_deref() {
        None => false,
        Some("--split") => true,
        Some(flag) => panic!("unknown option {flag}"),
    };
    assert!(args.next().is_none(), "too many arguments");

    // quick_cache #143, tests/invalidation_shared.rs::overweight_insert_invalidates_pending_load
    let cache = Cache::with_weighter(64, 64, ValueWeight);
    let checkpoint = || {
        println!("{}", json!({"value": cache.get(&1)}));
        if split {
            io::stdout().flush().unwrap();
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
            assert_eq!(line, "next\n");
        }
    };

    let GuardResult::Guard(old) = cache.get_value_or_guard(&1, None) else {
        panic!("expected the first load guard");
    };
    checkpoint();

    let mut waiter = pin!(cache.get_value_or_guard_async(&1));
    assert!(waiter
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    checkpoint();

    cache.insert(1, replacement);
    let value = cache.get(&1);
    let late_key = old.insert(7).ok().map(|()| "1");
    let reader = match waiter
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(Ok(hit)) => Some(hit),
        Poll::Ready(Err(_fresh_guard)) => None,
        Poll::Pending => panic!("waiter still pending after completion"),
    };
    println!(
        "{}",
        json!({"value": value, "final": cache.get(&1), "lateKey": late_key, "reader": reader})
    );
}
