use js_sys::{Array, Error, Promise};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};

use crate::runtime::{QueueCancellation, QueueSchedule as NativeQueueSchedule};

#[wasm_bindgen]
pub struct QueueSchedule(NativeQueueSchedule);

#[wasm_bindgen]
impl QueueSchedule {
    #[wasm_bindgen(constructor)]
    pub fn new(choices: &Array) -> Result<QueueSchedule, JsError> {
        let choices = choices
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .filter(|choice| {
                        (0.0..=9_007_199_254_740_991.0).contains(choice) && choice.fract() == 0.0
                    })
                    .map(|choice| choice as u64)
                    .ok_or_else(|| JsError::new("Queue choices must be nonnegative safe integers"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self(NativeQueueSchedule::new(choices)))
    }

    pub fn schedule(&self, queue: &str, label: &str, value: JsValue) -> ScheduledPromise {
        // Register the Promise reaction before returning to JavaScript. A
        // rejection is handled immediately even when its release gate is held.
        let source = JsFuture::from(Promise::resolve(&value));
        let (held, cancellation) = self.0.schedule_cancellable(queue, label, source);
        let promise = future_to_promise(async move {
            match held.await {
                Some(result) => result,
                None => {
                    let error = Error::new("Scheduled promise cancelled");
                    error.set_name("AbortError");
                    Err(error.into())
                }
            }
        });
        ScheduledPromise {
            promise,
            cancellation,
        }
    }

    #[wasm_bindgen(js_name = releaseOne)]
    pub fn release_one(&self) -> bool {
        self.0.release_one()
    }

    #[wasm_bindgen(js_name = pendingCount)]
    pub fn pending_count(&self) -> usize {
        self.0.pending_count()
    }

    pub fn released(&self) -> Vec<String> {
        self.0.released()
    }
}

#[wasm_bindgen]
pub struct ScheduledPromise {
    promise: Promise,
    cancellation: QueueCancellation,
}

#[wasm_bindgen]
impl ScheduledPromise {
    #[wasm_bindgen(getter)]
    pub fn promise(&self) -> Promise {
        self.promise.clone()
    }

    pub fn cancel(&self) -> bool {
        self.cancellation.cancel()
    }
}
