use std::{collections::BTreeMap, fmt};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TieBreak {
    #[default]
    Fifo,
    Seeded(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlError {
    ClockReversal,
    Overflow,
    TurnLimit,
}

impl fmt::Display for ControlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ClockReversal => "virtual time cannot move backwards",
            Self::Overflow => "virtual deadline or counter overflow",
            Self::TurnLimit => "virtual scheduler ran out of turns",
        })
    }
}

impl std::error::Error for ControlError {}

pub struct Scheduler<T> {
    now: u64,
    order: u64,
    tie_break: TieBreak,
    queue: BTreeMap<(u64, u64, u64), T>,
}

impl<T> Scheduler<T> {
    pub fn new(tie_break: TieBreak) -> Self {
        Self {
            now: 0,
            order: 0,
            tie_break,
            queue: BTreeMap::new(),
        }
    }

    pub fn now(&self) -> u64 {
        self.now
    }

    pub fn schedule(&mut self, delay: u64, event: T) -> Result<(), ControlError> {
        let deadline = self.now.checked_add(delay).ok_or(ControlError::Overflow)?;
        let order = self.order;
        self.order = order.checked_add(1).ok_or(ControlError::Overflow)?;
        let priority = match self.tie_break {
            TieBreak::Fifo => order,
            TieBreak::Seeded(seed) => shuffled(seed.wrapping_add(order)),
        };
        self.queue.insert((deadline, priority, order), event);
        Ok(())
    }

    pub fn run_until<E>(
        &mut self,
        horizon: u64,
        turns: usize,
        mut dispatch: impl FnMut(&mut Self, T) -> Result<(), E>,
    ) -> Result<usize, RunError<E>> {
        if horizon < self.now {
            return Err(RunError::Control(ControlError::ClockReversal));
        }

        let mut consumed = 0;
        while self
            .queue
            .first_key_value()
            .is_some_and(|((deadline, _, _), _)| *deadline <= horizon)
        {
            if consumed == turns {
                return Err(RunError::Control(ControlError::TurnLimit));
            }
            let ((at, _, _), event) = self.queue.pop_first().expect("pending event");
            self.now = at;
            dispatch(self, event).map_err(RunError::Dispatch)?;
            consumed += 1;
        }
        self.now = horizon;
        Ok(consumed)
    }
}

pub(crate) fn shuffled(seed: u64) -> u64 {
    let offset = seed.wrapping_add(0x9e3779b97f4a7c15);
    let first = (offset ^ (offset >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    let second = (first ^ (first >> 27)).wrapping_mul(0x94d049bb133111eb);
    second ^ (second >> 31)
}

#[derive(Debug, Eq, PartialEq)]
pub enum RunError<E> {
    Control(ControlError),
    Dispatch(E),
}

impl<E: fmt::Display> fmt::Display for RunError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Control(error) => write!(formatter, "{error}"),
            Self::Dispatch(error) => write!(formatter, "{error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for RunError<E> {}
