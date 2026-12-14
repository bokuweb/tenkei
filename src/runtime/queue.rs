use super::{RunReport, RunStop};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, VecDeque},
    future::{Future, poll_fn},
    hash::{DefaultHasher, Hash, Hasher},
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
    branches: Option<Vec<Branch>>,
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
            branches: None,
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
            let state = &mut *self.0.borrow_mut();
            if state.pending.is_empty() {
                return false;
            }
            let choice = state.choices.next();
            let index = if choice.is_some() || state.branches.is_some() {
                let mut seen = BTreeSet::new();
                let queues: Vec<_> = state
                    .pending
                    .iter()
                    .enumerate()
                    .filter_map(|(index, request)| {
                        seen.insert(request.queue.as_str()).then_some(index)
                    })
                    .collect();
                let width = queues.len() as u64;
                if let Some(branches) = &mut state.branches {
                    let mut heads = DefaultHasher::new();
                    for &index in &queues {
                        let request = &state.pending[index];
                        (&request.queue, &request.label).hash(&mut heads);
                    }
                    branches.push(Branch {
                        width,
                        heads: heads.finish(),
                    });
                }
                queues[(choice.unwrap_or_default() % width) as usize]
            } else {
                0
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

#[derive(PartialEq, Eq)]
struct Branch {
    width: u64,
    heads: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QueueStop<E> {
    /// The application check returned an error.
    Violation(E),
    /// The runtime did not finish or the driver left gates unreleased.
    Incomplete { stop: RunStop, pending: usize },
    /// The ordered queue heads changed while retracing the prefix.
    Diverged { step: usize },
    /// The run budget ran out before all release orders were checked.
    RunLimit,
}

#[derive(Debug, PartialEq, Eq)]
pub struct QueueFailure<E> {
    pub runs: usize,
    /// Replay with `QueueSchedule::new`. At the run limit this is the next untested prefix.
    pub choices: Vec<u64>,
    /// Labels released during the failing run. Empty at the run limit.
    pub released: Vec<String>,
    pub reason: QueueStop<E>,
}

/// Explore queue releases depth first, starting with FIFO. Return the number of runs
/// only after all orders complete. A run with no releases counts as one order.
///
/// Create a fresh application and runtime for each call. Use a finite turn limit
/// and return the report from `Runtime::run_queued` or an application violation.
/// Keep all inputs except the release order deterministic. Prefix checks compare
/// fingerprints of active queue names and head labels. They cannot detect
/// hidden state changes or guarantee deterministic application behavior.
pub fn explore_queues<E>(
    max_runs: usize,
    mut run: impl FnMut(&QueueSchedule) -> Result<RunReport, E>,
) -> Result<usize, QueueFailure<E>> {
    let mut choices = Vec::new();
    let mut prefix = Vec::new();
    for runs in 1..=max_runs {
        let schedule = QueueSchedule::new(choices.clone());
        schedule.0.borrow_mut().branches = Some(Vec::new());
        let outcome = run(&schedule);
        let branches = schedule.0.borrow_mut().branches.take().unwrap();
        let pending = schedule.pending_count();
        let drift = prefix
            .iter()
            .enumerate()
            .position(|(i, branch)| branches.get(i) != Some(branch));
        let reason = match outcome {
            Err(error) => Some(QueueStop::Violation(error)),
            Ok(report) if report.stop != RunStop::Idle || pending != 0 => {
                Some(QueueStop::Incomplete {
                    stop: report.stop,
                    pending,
                })
            }
            Ok(_) => drift.map(|step| QueueStop::Diverged { step }),
        };
        choices.resize(branches.len(), 0);
        if let Some(reason) = reason {
            return Err(QueueFailure {
                runs,
                choices,
                released: schedule.released(),
                reason,
            });
        }
        let Some(step) = branches
            .iter()
            .enumerate()
            .rposition(|(i, branch)| choices[i] + 1 < branch.width)
        else {
            return Ok(runs);
        };
        choices.truncate(step + 1);
        choices[step] += 1;
        prefix = branches;
        prefix.truncate(step + 1);
    }
    Err(QueueFailure {
        runs: max_runs,
        choices,
        released: Vec::new(),
        reason: QueueStop::RunLimit,
    })
}
