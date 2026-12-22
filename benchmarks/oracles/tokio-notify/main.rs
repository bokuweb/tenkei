use std::future::Future;
use std::io::{self, Write};
use std::pin::pin;
use std::task::{Context, Waker};
use tokio::sync::Notify;

fn main() {
    let mut args = std::env::args().skip(1);
    let case = args.next().expect("expected one case name");
    let split = match args.next().as_deref() {
        None => false,
        Some("--split") => true,
        Some(flag) => panic!("unknown option {flag}"),
    };
    assert!(args.next().is_none(), "too many arguments");
    let notify = Notify::new();
    let mut cx = Context::from_waker(Waker::noop());
    let mut a = Box::pin(notify.notified());
    if case == "registered" {
        assert!(a.as_mut().poll(&mut cx).is_pending());
    }

    notify.notify_waiters();
    notify.notify_one();
    match case.as_str() {
        "poll" | "registered" => assert!(a.as_mut().poll(&mut cx).is_ready()),
        "enable" => assert!(a.as_mut().enable()),
        "drop" => {}
        name => panic!("unknown case {name}"),
    }
    drop(a);

    if split {
        println!("ready");
        io::stdout().flush().unwrap();
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        assert_eq!(line, "next\n");
    }

    // B was created after the broadcast. Only the single permit can wake it.
    let ready = pin!(notify.notified()).poll(&mut cx).is_ready();
    assert!(pin!(notify.notified()).poll(&mut cx).is_pending());
    println!(r#"{{"value":{ready},"ok":{ready}}}"#);
}
