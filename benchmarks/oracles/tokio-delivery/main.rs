use std::panic;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use tokio::sync::mpsc::{channel, error::TryRecvError};
use tokio::sync::RwLock;

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn release(capacity: usize, control: bool) {
    let (tx, mut rx) = channel::<()>(capacity);
    let first = (capacity == 2).then(|| tx.clone().try_reserve_owned().unwrap());
    let permit = tx.clone().try_reserve_owned().unwrap();
    rx.close();
    assert!(rx.is_closed() && rx.is_empty());
    assert_eq!(tx.capacity(), 0);

    let count = Arc::new(WakeCount::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    assert_eq!(rx.poll_recv(&mut cx), Poll::Pending);
    assert_eq!(count.0.load(Ordering::Relaxed), 0);

    let first_wakes = first.map(|permit| {
        permit.release();
        let wakes = count.0.load(Ordering::Relaxed);
        assert_eq!(rx.poll_recv(&mut cx), Poll::Pending);
        wakes
    });

    // Keep a sender alive so dropping the last sender cannot mask a missed wake.
    let _sender = if control {
        drop(permit);
        tx
    } else {
        permit.release()
    };
    let wakes = count.0.load(Ordering::Relaxed);
    let closed = rx.poll_recv(&mut cx) == Poll::Ready(None);
    if let Some(first) = first_wakes {
        let ok = first == 0 && wakes == 1 && closed;
        println!(r#"{{"value":[{first},{wakes},{closed}],"ok":{ok}}}"#);
    } else {
        assert!(closed);
        println!(r#"{{"value":{wakes},"ok":{}}}"#, wakes > 0);
    }
}

fn receive(control: bool) {
    let (tx, mut rx) = channel(1);
    let permit = (!control).then(|| tx.try_reserve().unwrap());
    assert_eq!(tx.capacity(), usize::from(control));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    rx.close();
    assert!(rx.is_closed() && rx.is_empty());

    let state = rx.try_recv().unwrap_err();
    let expected = if let Some(permit) = permit {
        permit.send(42);
        assert_eq!(rx.try_recv(), Ok(42));
        TryRecvError::Empty
    } else {
        TryRecvError::Disconnected
    };
    println!(r#"{{"value":"{state:?}","ok":{}}}"#, state == expected);
}

fn readers(max: u32) {
    let hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    let result = panic::catch_unwind(|| RwLock::with_max_readers((), max));
    panic::set_hook(hook);
    if let Err(payload) = &result {
        let message = payload.downcast_ref::<String>().expect("assertion message");
        assert!(
            message.contains("a RwLock may not be created with 0 readers"),
            "{message}"
        );
    }
    let rejected = result.is_err();
    let ok = rejected == (max == 0);
    println!(r#"{{"value":{rejected},"ok":{ok}}}"#);
}

fn main() {
    let mut args = std::env::args().skip(1);
    assert_eq!(args.len(), 1, "expected one case name");
    match args.next().unwrap().as_str() {
        "release" => release(1, false),
        "release-control" => release(1, true),
        "multi" => release(2, false),
        "multi-control" => release(2, true),
        "readers" => readers(0),
        "readers-control" => readers(1),
        "receive" => receive(false),
        "receive-control" => receive(true),
        name => panic!("unknown case {name}"),
    }
}
