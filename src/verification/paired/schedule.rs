use serde::Deserialize;

/// Times are integer milliseconds relative to the start of the replay.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaySchedule {
    max_events: usize,
    until: u64,
    events: Vec<Event>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Event {
    kind: Kind,
    at: u64,
    id: usize,
    #[serde(default, deserialize_with = "super::deserialize_non_null")]
    delay: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Start,
    Complete,
    Set,
    Interval,
    Fire,
    Clear,
    Tick,
}

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Waiting,
    Running,
    Done,
}

struct Timer {
    since: u64,
    delay: u64,
    recurring: bool,
}

impl ReplaySchedule {
    pub(super) fn budget(&self) -> (usize, u64) {
        (self.max_events, self.until)
    }

    pub(super) fn validate(&self, operations: usize) -> Result<(), &'static str> {
        use Kind::*;
        if self.until == 0 || self.events.len() > self.max_events {
            return Err("Invalid schedule budget or too many events");
        }
        if !matches!(self.events.last(), Some(Event { kind: Tick, at, .. }) if *at == self.until) {
            return Err("Missing final tick at the replay deadline");
        }
        let mut jobs = vec![Job::Waiting; operations];
        let mut timers: Vec<Option<Timer>> = vec![None];
        let mut now = 0;
        let mut fired = false;
        for &Event {
            kind,
            at,
            id,
            delay,
        } in &self.events
        {
            if at < now {
                return Err("Schedule time moved backwards");
            }
            now = at;
            if delay.is_some() && !matches!(kind, Set | Interval) {
                return Err("Unexpected timer delay");
            }
            match kind {
                Start | Complete => {
                    let job = jobs.get_mut(id).ok_or("Unknown job")?;
                    *job = match (kind, *job) {
                        (Start, Job::Waiting) => Job::Running,
                        (Complete, Job::Running) => Job::Done,
                        _ => return Err("Invalid job transition"),
                    };
                }
                Set | Interval => {
                    if id != timers.len() {
                        return Err("Timer IDs must start at one and increase by one");
                    }
                    timers.push(Some(Timer {
                        since: at,
                        delay: delay.ok_or("Missing timer delay")?,
                        recurring: kind == Interval,
                    }));
                }
                Clear | Fire => {
                    let slot = timers.get_mut(id).ok_or("Unknown timer")?;
                    let mut timer = slot.take().ok_or("Inactive timer")?;
                    if kind == Fire {
                        if at - timer.since < timer.delay {
                            return Err("Timer fired too early");
                        }
                        fired = true;
                        if timer.recurring {
                            timer.since = at;
                            *slot = Some(timer);
                        }
                    }
                }
                Tick if id != 0 => return Err("Invalid tick ID"),
                Tick => {}
            }
        }
        if !fired || jobs.iter().any(|j| *j != Job::Done) || timers.iter().any(Option::is_some) {
            return Err("Expected a fired timer, completed jobs and no pending timers");
        }
        Ok(())
    }
}
