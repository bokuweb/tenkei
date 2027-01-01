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
mod lint;
mod mutation;
mod observation;
mod probe;
mod queue;
mod work;

#[wasm_bindgen(js_name = lawChanges)]
pub fn law_changes(base: &str, current: &str) -> Result<String, JsError> {
    let changes = crate::verification::law_changes(
        &serde_json::from_str(base)?,
        &serde_json::from_str(current)?,
    )
    .map_err(|s| JsError::new(&s))?;
    Ok(serde_json::to_string(&changes)?)
}

#[wasm_bindgen(js_name = parseRegressionCase)]
pub fn parse_regression_case(source: &str) -> Result<String, JsError> {
    let case = crate::verification::RegressionCase::parse(source).map_err(|s| JsError::new(&s))?;
    Ok(serde_json::to_string(&case)?)
}

#[wasm_bindgen(js_name = checkConformance)]
pub fn check_conformance(input: &str) -> Result<String, JsError> {
    #[derive(serde::Deserialize)]
    struct Input {
        law: String,
        executions: Vec<crate::conformance::Execution>,
        reference: Vec<Vec<crate::Step>>,
    }
    let input: Input = serde_json::from_str(input)?;
    let report = crate::conformance::check(&input.law, &input.executions, &input.reference)
        .map_err(JsError::new)?;
    Ok(serde_json::to_string(&report)?)
}

#[wasm_bindgen(js_name = actionPaths)]
pub fn action_paths(actions: usize, depth: usize, limit: usize) -> Result<String, JsError> {
    let paths = crate::conformance::action_paths(actions, depth, limit).map_err(JsError::new)?;
    Ok(serde_json::to_string(&paths)?)
}

#[wasm_bindgen(js_name = classifyPairedRegression)]
pub fn classify_paired_regression(source: &str) -> Result<String, JsError> {
    let pair: crate::verification::paired::PairedRegression = serde_json::from_str(source)?;
    let detection = pair.classify().map_err(JsError::new)?;
    Ok(serde_json::to_string(&detection)?)
}

#[wasm_bindgen(js_name = auditDelivery)]
pub fn audit_delivery(source: &str) -> Result<String, JsError> {
    let replay: crate::verification::delivery::DeliveryReplay = serde_json::from_str(source)?;
    let report = replay.audit().map_err(JsError::new)?;
    Ok(serde_json::to_string(&report)?)
}

#[wasm_bindgen(js_name = auditIsolation)]
pub fn audit_isolation(source: &str) -> Result<String, JsError> {
    use crate::verification::isolation::{Event, audit};
    let events: Vec<Event> = serde_json::from_str(source)?;
    let violations = audit(&events).map_err(JsError::new)?;
    Ok(serde_json::to_string(&violations)?)
}

#[wasm_bindgen(js_name = auditSerial)]
pub fn audit_serial(source: &str) -> Result<String, JsError> {
    let history: crate::verification::serial::SerialHistory = serde_json::from_str(source)?;
    let report = history.audit().map_err(JsError::new)?;
    Ok(serde_json::to_string(&report)?)
}
