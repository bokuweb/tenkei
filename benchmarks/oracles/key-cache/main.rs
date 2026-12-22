use quick_cache::sync::{Cache, GuardResult};
use serde_json::json;
use std::io::{self, Write};

enum Finish {
    GuardInsert,
    Drop,
    Naive,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (key, finish) = match args.next().as_deref() {
        Some("guard-insert") => (1, Finish::GuardInsert),
        Some("drop") => (1, Finish::Drop),
        Some("naive") => (1, Finish::Naive),
        Some("different-key") => (2, Finish::Naive),
        _ => panic!("expected guard-insert, drop, naive or different-key"),
    };
    let split = match args.next().as_deref() {
        None => false,
        Some("--split") => true,
        Some(flag) => panic!("unknown option {flag}"),
    };
    assert!(args.next().is_none(), "too many arguments");
    let advance = || {
        if split {
            io::stdout().flush().unwrap();
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
            assert_eq!(line, "next\n");
        }
    };

    let cache = Cache::new(64);
    let GuardResult::Guard(guard) = cache.get_value_or_guard(&key, None) else {
        panic!("expected a miss");
    };
    println!("{}", json!({"value": cache.get(&key)}));
    advance();

    cache.insert(1, 1);
    println!("{}", json!({"value": cache.get(&1)}));
    advance();

    cache.insert(1, 2);
    let value = cache.get(&1);
    let late_key = match finish {
        Finish::GuardInsert => guard.insert(0).ok().map(|()| key),
        Finish::Drop => {
            drop(guard);
            None
        }
        Finish::Naive => {
            drop(guard);
            cache.insert(key, 0);
            Some(key)
        }
    };
    println!(
        "{}",
        json!({
            "value": value,
            "final": cache.get(&1),
            "lateKey": late_key.map(|k| k.to_string())
        })
    );
}
