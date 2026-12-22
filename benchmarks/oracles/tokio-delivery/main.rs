use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use tokio::sync::mpsc::{channel, error::TryRecvError};

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn release(control: bool) {
    let (tx, mut rx) = channel::<()>(1);
    let permit = tx.clone().try_reserve_owned().unwrap();
    rx.close();
    assert!(rx.is_closed() && rx.is_empty());
    assert_eq!(tx.capacity(), 0);

    let count = Arc::new(WakeCount::default());
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    assert_eq!(rx.poll_recv(&mut cx), Poll::Pending);
    assert_eq!(count.0.load(Ordering::Relaxed), 0);

    // Keep a sender alive so dropping the last sender cannot mask a missed wake.
    let _sender = if control {
        drop(permit);
        tx
    } else {
        permit.release()
    };
    let wakes = count.0.load(Ordering::Relaxed);
    assert_eq!(rx.poll_recv(&mut cx), Poll::Ready(None));
    println!(r#"{{"value":{wakes},"ok":{}}}"#, wakes > 0);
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

fn main() {
    let mut args = std::env::args().skip(1);
    assert_eq!(args.len(), 1, "expected one case name");
    match args.next().unwrap().as_str() {
        "release" => release(false),
        "release-control" => release(true),
        "receive" => receive(false),
        "receive-control" => receive(true),
        name => panic!("unknown case {name}"),
    }
}
