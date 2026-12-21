use js_sys::{Array, Function};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = forwardCutBy)]
pub fn forward_cut_by(
    cuts: &Array,
    observed: JsValue,
    from: u32,
    same: &Function,
) -> Result<Option<u32>, JsValue> {
    for index in from..cuts.length() {
        if same
            .call2(&JsValue::UNDEFINED, &cuts.get(index), &observed)?
            .is_truthy()
        {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

#[wasm_bindgen(js_name = windowBoundarySchedule)]
pub fn window_boundary_schedule(
    interval: u64,
    arrivals: &[u64],
    offset: i64,
) -> Result<Vec<u64>, JsError> {
    let interval = std::num::NonZeroU64::new(interval)
        .ok_or_else(|| JsError::new("Expected a positive interval"))?;
    crate::runtime::window_boundary_schedule(interval, arrivals, offset).map_err(JsError::new)
}

type Deadline = (u64, u64);

struct Timer {
    id: u32,
    callback: Function,
    interval: Option<u32>,
}

#[wasm_bindgen]
pub struct OracleClock {
    elapsed: u64,
    sequence: u64,
    remaining: u64,
    queue: BTreeMap<Deadline, Timer>,
    deadlines: BTreeMap<u32, Deadline>,
}

impl OracleClock {
    fn enqueue(&mut self, delay: u32, timer: Timer) {
        let key = (self.elapsed + u64::from(delay), self.sequence);
        self.sequence += 1;
        self.deadlines.insert(timer.id, key);
        self.queue.insert(key, timer);
    }
}

#[wasm_bindgen]
impl OracleClock {
    #[wasm_bindgen(constructor)]
    pub fn new(max_timers: u64) -> Self {
        Self {
            elapsed: 0,
            sequence: 0,
            remaining: max_timers,
            queue: BTreeMap::new(),
            deadlines: BTreeMap::new(),
        }
    }

    pub fn elapsed(&self) -> u64 {
        self.elapsed
    }

    pub fn pending(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn schedule(&mut self, id: u32, delay: u32, repeat: bool, callback: Function) {
        self.cancel(id);
        self.enqueue(
            delay,
            Timer {
                id,
                callback,
                interval: repeat.then_some(delay.max(1)),
            },
        );
    }

    pub fn cancel(&mut self, id: u32) {
        if let Some(key) = self.deadlines.remove(&id) {
            self.queue.remove(&key);
        }
    }

    pub fn next(&mut self, until: Option<u64>) -> Result<Option<Function>, JsError> {
        if let Some(horizon) = until {
            if horizon < self.elapsed {
                return Err(JsError::new("Virtual time cannot move backwards"));
            }
            if self
                .queue
                .first_key_value()
                .is_none_or(|(&(at, _), _)| at > horizon)
            {
                self.elapsed = horizon;
                return Ok(None);
            }
        }
        let Some((&(deadline, _), _)) = self.queue.first_key_value() else {
            return Ok(None);
        };
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| JsError::new("bounded clock"))?;
        self.elapsed = deadline;
        let (_, timer) = self.queue.pop_first().expect("timer due");
        self.deadlines.remove(&timer.id);
        if let Some(interval) = timer.interval {
            let callback = timer.callback.clone();
            self.enqueue(interval, timer);
            Ok(Some(callback))
        } else {
            Ok(Some(timer.callback))
        }
    }
}
