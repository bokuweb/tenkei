use std::collections::BTreeMap;

use wasm_bindgen::prelude::*;

use crate::probe::{Probes, WorkBound};

#[wasm_bindgen]
pub struct ProbeRecorder(Probes);

#[wasm_bindgen]
impl ProbeRecorder {
    #[wasm_bindgen(constructor)]
    pub fn new(control: &str) -> Result<ProbeRecorder, JsError> {
        Ok(Self(Probes::new(serde_json::from_str(control)?)))
    }

    pub fn record(&mut self, name: &str, entered: bool) {
        self.0.record(name, entered);
    }

    pub fn count(&self, name: &str) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.0.count(name))?)
    }

    pub fn compare(&self, expected: &str) -> Result<String, JsError> {
        let expected: BTreeMap<String, bool> = serde_json::from_str(expected)?;
        Ok(serde_json::to_string(&self.0.compare(&expected).err())?)
    }
}

#[wasm_bindgen(js_name = checkWorkBound)]
pub fn check_work_bound(
    ratio_hundredths: u32,
    baseline: u64,
    observed: u64,
) -> Result<bool, JsError> {
    let bound = WorkBound::from_hundredths(ratio_hundredths)
        .ok_or_else(|| JsError::new("Work limit ratio must be at least 100 hundredths"))?;
    Ok(bound.check(baseline, observed).is_ok())
}

#[wasm_bindgen(js_name = workViolations)]
pub fn work_violations(clean: &str, active: &str) -> Result<String, JsError> {
    use crate::probe::WorkSample;
    let clean: Vec<WorkSample> = serde_json::from_str(clean)?;
    let active: Vec<WorkSample> = serde_json::from_str(active)?;
    Ok(serde_json::to_string(&crate::probe::work_violations(
        &clean, &active,
    ))?)
}
