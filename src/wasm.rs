use wasm_bindgen::prelude::*;

use crate::{compare_json, read_trace};

#[wasm_bindgen(js_name = parseTrace)]
pub fn parse_trace(source: &str) -> Result<String, JsError> {
    let trace = read_trace(source)?;
    Ok(serde_json::to_string(&trace)?)
}

#[wasm_bindgen(js_name = compareObservations)]
pub fn compare_observations(source: &str) -> Result<String, JsError> {
    let mismatch = compare_json(source)?;
    Ok(serde_json::to_string(&mismatch)?)
}

mod campaign;
mod config;
mod probe;
mod queue;
