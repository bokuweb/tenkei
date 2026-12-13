use wasm_bindgen::prelude::*;

use crate::{compare_json, read_counterexample_trace, read_trace};

#[wasm_bindgen(js_name = parseTrace)]
pub fn parse_trace(source: &str) -> Result<String, JsError> {
    let trace = read_trace(source)?;
    Ok(serde_json::to_string(&trace)?)
}

#[wasm_bindgen(js_name = parseCounterexampleTrace)]
pub fn parse_counterexample_trace(source: &str, unit_paths: &str) -> Result<String, JsError> {
    let unit_paths: Vec<String> = serde_json::from_str(unit_paths)?;
    let unit_paths = unit_paths.iter().map(String::as_str).collect::<Vec<_>>();
    let trace = read_counterexample_trace(source, &unit_paths)?;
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
mod control;
mod gaps;
mod history;
mod laws;
mod mutation;
mod observation;
mod probe;
mod queue;
mod work;
