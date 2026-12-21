mod queue;
mod window;

pub use queue::{QueueCancellation, QueueFailure, QueueSchedule, QueueStop, explore_queues};
pub use window::window_boundary_schedule;

use crate::schedule::{ControlError, TieBreak, shuffled};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, Weak},
    task::{Context, Poll, Wake, Waker},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStop {
    /// All tasks and waits are complete.
    Idle,
    /// The next timer is beyond the current time in `run_ready`.
    Waiting,
    /// Pending tasks need a wake and no virtual timer can provide one.
    Stalled,
    /// The requested time was reached and work due there was processed.
    ReachedHorizon,
    /// More work is available within the horizon.
    TurnLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunReport {
    pub turns: usize,
    pub stop: RunStop,
}

/// Identifies a task within the runtime that spawned it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskId(u64);

type TimerKey = (u64, u64, u64);

struct Timers {
    now: u64,
    next_order: u64,
    tie_break: TieBreak,
    pending: BTreeMap<TimerKey, Waker>,
}

#[derive(Clone)]
pub struct Clock(Rc<RefCell<Timers>>);

impl Clock {
    pub fn now(&self) -> u64 {
        self.0.borrow().now
    }

    /// Create a wait whose deadline is relative to the current virtual time.
    /// The wait enters the queue on its first poll.
    pub fn sleep(&self, delay: u64) -> Result<Sleep, ControlError> {
        let mut timers = self.0.borrow_mut();
        let deadline = timers
            .now
            .checked_add(delay)
            .ok_or(ControlError::Overflow)?;
        let order = timers.next_order;
        timers.next_order = order.checked_add(1).ok_or(ControlError::Overflow)?;
        let priority = match timers.tie_break {
            TieBreak::Fifo => order,
            TieBreak::Seeded(seed) => shuffled(seed.wrapping_add(order)),
        };
        Ok(Sleep {
            clock: self.clone(),
            key: (deadline, priority, order),
            registered: false,
        })
    }

    /// Yield a supplied response after a virtual delay.
    pub fn deliver<T>(
        &self,
        delay: u64,
        value: T,
    ) -> Result<impl Future<Output = T> + use<T>, ControlError> {
        let wait = self.sleep(delay)?;
        Ok(async move {
            wait.await;
            value
        })
    }
}

#[must_use = "sleep futures must be polled to register a wait"]
pub struct Sleep {
    clock: Clock,
    key: TimerKey,
    registered: bool,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let waker = context.waker().clone();
        let replaced = {
            let mut timers = self.clock.0.borrow_mut();
            if self.registered && !timers.pending.contains_key(&self.key) {
                return Poll::Ready(());
            }
            timers.pending.insert(self.key, waker)
        };
        self.registered = true;
        drop(replaced);
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if self.registered {
            let removed = self.clock.0.borrow_mut().pending.remove(&self.key);
            drop(removed);
        }
    }
}

#[derive(Default)]
struct ReadyTasks {
    queue: VecDeque<TaskId>,
    queued: BTreeMap<TaskId, bool>,
}

impl ReadyTasks {
    fn wake(&mut self, task: TaskId) {
        if let Some(queued) = self.queued.get_mut(&task)
            && !*queued
        {
            *queued = true;
            self.queue.push_back(task);
        }
    }

    fn pop(&mut self) -> Option<TaskId> {
        let task = self.queue.pop_front()?;
        self.queued.insert(task, false);
        Some(task)
    }

    fn remove(&mut self, task: TaskId) {
        if self.queued.remove(&task) == Some(true) {
            self.queue.retain(|queued| *queued != task);
        }
    }
}

struct TaskWake {
    task: TaskId,
    ready: Weak<Mutex<ReadyTasks>>,
}

impl Wake for TaskWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Some(ready) = self.ready.upgrade() {
            ready.lock().unwrap().wake(self.task);
        }
    }
}

struct Task {
    future: Pin<Box<dyn Future<Output = ()>>>,
    waker: Waker,
}

#[derive(Clone, Copy)]
enum Advance {
    Ready,
    Until(u64),
    Auto,
}

/// Run local Rust futures with injected virtual time. Runnable tasks are polled
/// in wake order before the next timer is released. A turn is one task poll
/// or one timer release. Each poll must return for the turn bound to apply.
/// Use clock-driven effects for reproducible scheduling. External sources of
/// wake signals operate on their own schedule.
pub struct Runtime {
    clock: Clock,
    ready: Arc<Mutex<ReadyTasks>>,
    tasks: BTreeMap<TaskId, Task>,
    next_task: u64,
}

impl Runtime {
    pub fn new(tie_break: TieBreak) -> Self {
        Self {
            clock: Clock(Rc::new(RefCell::new(Timers {
                now: 0,
                next_order: 0,
                tie_break,
                pending: BTreeMap::new(),
            }))),
            ready: Arc::default(),
            tasks: BTreeMap::new(),
            next_task: 0,
        }
    }

    pub fn clock(&self) -> Clock {
        self.clock.clone()
    }

    pub fn spawn(
        &mut self,
        future: impl Future<Output = ()> + 'static,
    ) -> Result<TaskId, ControlError> {
        let task = TaskId(self.next_task);
        self.next_task = self
            .next_task
            .checked_add(1)
            .ok_or(ControlError::Overflow)?;
        let waker = Waker::from(Arc::new(TaskWake {
            task,
            ready: Arc::downgrade(&self.ready),
        }));
        self.tasks.insert(
            task,
            Task {
                future: Box::pin(future),
                waker,
            },
        );
        let mut ready = self.ready.lock().unwrap();
        ready.queued.insert(task, false);
        ready.wake(task);
        Ok(task)
    }

    /// Drop a pending task and any waits owned by it.
    pub fn cancel(&mut self, task: TaskId) -> bool {
        self.ready.lock().unwrap().remove(task);
        self.tasks.remove(&task).is_some()
    }

    /// Poll runnable tasks and release timers due now without advancing time.
    pub fn run_ready(&mut self, turn_limit: usize) -> RunReport {
        self.drive(Advance::Ready, turn_limit, None)
    }

    /// Advance up to an inclusive horizon. A turn limit leaves the runtime
    /// resumable at the last time reached.
    pub fn run_until(
        &mut self,
        horizon: u64,
        turn_limit: usize,
    ) -> Result<RunReport, ControlError> {
        if horizon < self.clock.now() {
            return Err(ControlError::ClockReversal);
        }
        Ok(self.drive(Advance::Until(horizon), turn_limit, None))
    }

    /// Advance to each pending deadline until no more progress can be made or
    /// the turn limit is reached.
    pub fn run(&mut self, turn_limit: usize) -> RunReport {
        self.drive(Advance::Auto, turn_limit, None)
    }

    /// Drive tasks while releasing an explicit I/O queue. When no task is
    /// runnable, release pending gates before advancing virtual time. Each
    /// task poll and release made by the runtime counts as one turn. A pending
    /// source can still stall after release.
    pub fn run_queued(&mut self, schedule: &QueueSchedule, turn_limit: usize) -> RunReport {
        self.drive(Advance::Auto, turn_limit, Some(schedule))
    }

    fn drive(
        &mut self,
        advance: Advance,
        turn_limit: usize,
        queue: Option<&QueueSchedule>,
    ) -> RunReport {
        let horizon = match advance {
            Advance::Ready => self.clock.now(),
            Advance::Until(at) => at,
            Advance::Auto => u64::MAX,
        };
        let mut turns = 0;
        let stop = loop {
            let mut ready = self.ready.lock().unwrap();
            if !ready.queue.is_empty() {
                if turns == turn_limit {
                    break RunStop::TurnLimit;
                }
                let task = ready.pop().expect("runnable task");
                drop(ready);
                let running = self.tasks.get_mut(&task).expect("registered task");
                let mut context = Context::from_waker(&running.waker);
                if running.future.as_mut().poll(&mut context).is_ready() {
                    self.cancel(task);
                }
                turns += 1;
                continue;
            }
            drop(ready);

            if let Some(queue) = queue
                && queue.pending_count() != 0
            {
                if turns == turn_limit {
                    break RunStop::TurnLimit;
                }
                queue.release_one();
                turns += 1;
                continue;
            }

            let mut timers = self.clock.0.borrow_mut();
            if let Some((&(deadline, _, _), _)) = timers.pending.first_key_value()
                && deadline <= horizon
            {
                if turns == turn_limit {
                    break RunStop::TurnLimit;
                }
                let (_, waker) = timers.pending.pop_first().expect("due timer");
                timers.now = timers.now.max(deadline);
                drop(timers);
                waker.wake();
                turns += 1;
                continue;
            }

            break match advance {
                Advance::Until(_) => {
                    timers.now = horizon;
                    RunStop::ReachedHorizon
                }
                _ if !timers.pending.is_empty() => RunStop::Waiting,
                _ if self.tasks.is_empty() => RunStop::Idle,
                _ => RunStop::Stalled,
            };
        };

        RunReport { turns, stop }
    }
}
