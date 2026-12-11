use serde::Deserialize;
use serde_json::Value;
use wasm_bindgen::prelude::*;

use crate::evidence::{ObservationEvidence, ObservationRoute};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    key: ObservationRoute,
    observations: Vec<Value>,
}

#[wasm_bindgen(js_name = encodeObservationEvidence)]
pub fn encode_observation_evidence(source: &str) -> Result<String, JsError> {
    let input: Capture = serde_json::from_str(source)?;
    let record = ObservationEvidence::new(input.key, &input.observations)?;
    Ok(serde_json::to_string(&record)?)
}
