use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, VecDeque},
    future::{Future, poll_fn},
    pin::pin,
    rc::{Rc, Weak},
    task::{Poll, Waker},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GateState {
    #[default]
    Pending,
    Released,
    Cancelled,
    Complete,
}

#[derive(Default)]
struct Gate {
    state: Cell<GateState>,
    waiter: RefCell<Option<Waker>>,
}

impl Gate {
    fn release(&self) {
        self.state.set(GateState::Released);
        self.notify(true);
    }

    fn notify(&self, wake: bool) {
        let waiter = self.waiter.take();
        if let Some(waiter) = waiter
            && wake
        {
            waiter.wake();
        }
    }
}

struct Request {
    queue: String,
    label: String,
    gate: Rc<Gate>,
}

struct State {
    choices: std::vec::IntoIter<u64>,
    pending: VecDeque<Request>,
    released: Vec<String>,
}

/// Releases explicitly scheduled futures in an order supplied by the history.
///
/// Each choice selects an active queue modulo the number of active queues,
/// ordered by their first appearance among pending requests. Each queue
/// releases FIFO. After choices run out, requests release in global FIFO order.
#[derive(Clone)]
pub struct QueueSchedule(Rc<RefCell<State>>);

impl QueueSchedule {
    pub fn new(choices: Vec<u64>) -> Self {
        Self(Rc::new(RefCell::new(State {
            choices: choices.into_iter(),
            pending: VecDeque::new(),
            released: Vec::new(),
        })))
    }

    /// Register a future immediately. Its consumer polls the producer, but
    /// cannot receive its output until the gate has released. Dropping the
    /// returned future cancels any unreleased request.
    pub fn schedule<F: Future>(
        &self,
        queue: &str,
        label: &str,
        future: F,
    ) -> impl Future<Output = F::Output> + use<F> {
        let (held, _) = self.schedule_cancellable(queue, label, future);
        async move { held.await.expect("no cancellation handle was retained") }
    }

    /// Also return a handle that can stop observing the producer after
    /// registration. The held future yields `None` when cancelled.
    pub fn schedule_cancellable<F: Future>(
        &self,
        queue: &str,
        label: &str,
        future: F,
    ) -> (
        impl Future<Output = Option<F::Output>> + use<F>,
        QueueCancellation,
    ) {
        let gate = Rc::new(Gate::default());
        let request = Request {
            queue: queue.to_owned(),
            label: label.to_owned(),
            gate: gate.clone(),
        };
        self.0.borrow_mut().pending.push_back(request);
        let ticket = QueueCancellation {
            schedule: Rc::downgrade(&self.0),
            gate,
        };
        let wait = Wait(ticket.clone());
        let held = async move {
            let mut source = pin!(future);
            let mut output = None;
            poll_fn(|context| {
                let gate = &wait.0.gate;
                let previous = gate.waiter.replace(Some(context.waker().clone()));
                drop(previous);
                if gate.state.get() != GateState::Cancelled
                    && output.is_none()
                    && let Poll::Ready(value) = source.as_mut().poll(context)
                {
                    output = Some(value);
                }
                match gate.state.get() {
                    GateState::Cancelled => {
                        gate.notify(false);
                        Poll::Ready(None)
                    }
                    GateState::Released if output.is_some() => {
                        gate.state.set(GateState::Complete);
                        gate.notify(false);
                        Poll::Ready(output.take())
                    }
                    _ => Poll::Pending,
                }
            })
            .await
        };
        (held, ticket)
    }

    /// Release one gate. This marks its output observable once the producer is
    /// ready. An empty queue keeps the next choice for a later request.
    pub fn release_one(&self) -> bool {
        let gate = {
            let mut state = self.0.borrow_mut();
            if state.pending.is_empty() {
                return false;
            }
            let index = match state.choices.next() {
                Some(choice) => {
                    let mut seen = BTreeSet::new();
                    let queues: Vec<_> = state
                        .pending
                        .iter()
                        .enumerate()
                        .filter_map(|(index, request)| {
                            seen.insert(request.queue.as_str()).then_some(index)
                        })
                        .collect();
                    queues[(choice % queues.len() as u64) as usize]
                }
                None => 0,
            };
            let request = state.pending.remove(index).expect("selected pending gate");
            state.released.push(request.label);
            request.gate
        };
        gate.release();
        true
    }

    pub fn released(&self) -> Vec<String> {
        self.0.borrow().released.clone()
    }

    pub fn pending_count(&self) -> usize {
        self.0.borrow().pending.len()
    }
}

/// Stops observing a scheduled result without requiring the driver to drop its
/// own outer future.
#[derive(Clone)]
pub struct QueueCancellation {
    schedule: Weak<RefCell<State>>,
    gate: Rc<Gate>,
}

impl QueueCancellation {
    pub fn cancel(&self) -> bool {
        self.close(true)
    }

    fn close(&self, wake: bool) -> bool {
        let previous = self.gate.state.get();
        if matches!(previous, GateState::Complete | GateState::Cancelled) {
            return false;
        }
        self.gate.state.set(GateState::Cancelled);
        if previous == GateState::Pending
            && let Some(schedule) = self.schedule.upgrade()
        {
            let mut state = schedule.borrow_mut();
            if let Some(index) = state
                .pending
                .iter()
                .position(|request| Rc::ptr_eq(&request.gate, &self.gate))
            {
                state.pending.remove(index);
            }
        }
        self.gate.notify(wake);
        true
    }
}

// Keep the registration alive across polls, including before the first poll.
struct Wait(QueueCancellation);

impl Drop for Wait {
    fn drop(&mut self) {
        self.0.close(false);
    }
}
