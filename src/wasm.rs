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

#[wasm_bindgen(js_name = forwardCut)]
pub fn forward_cut(source: &str) -> Result<Option<usize>, JsError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        cuts: Vec<serde_json::Value>,
        observed: serde_json::Value,
        from: u64,
    }
    let input: Input = serde_json::from_str(source)?;
    Ok(usize::try_from(input.from).ok().and_then(|from| {
        crate::campaign::forward_cut(&input.cuts, &input.observed, from, PartialEq::eq)
    }))
}

mod campaign;
mod config;
mod probe;
mod queue;
