use serde::Deserialize;
use wasm_bindgen::prelude::*;

use crate::evidence::{ObservationEvidence, ObservationRoute};
use crate::mutation::{
    CallBudget, CallCut, Comparison, MutationSwitch as CoreSwitch, RuntimeEvidence,
    RuntimeWorkPolicy, call_budgets, classify_runtime, index_runtime_evidence, validates_call_cut,
};

#[wasm_bindgen]
pub struct MutationSwitch(CoreSwitch);

#[wasm_bindgen]
impl MutationSwitch {
    #[wasm_bindgen(constructor)]
    pub fn new(active: Option<String>) -> Self {
        Self(CoreSwitch::new(active))
    }

    pub fn declare(&mut self, site: &str) {
        self.0.declare(site);
    }

    #[wasm_bindgen(js_name = enableCallBudget)]
    pub fn enable_call_budget(&mut self, key: &str, budget: Option<String>) -> Result<(), JsError> {
        let key: ObservationRoute = serde_json::from_str(key)?;
        let budget = budget
            .as_deref()
            .map(serde_json::from_str::<CallBudget>)
            .transpose()?;
        self.0
            .enable_call_budget(key, budget)
            .map_err(|error| JsError::new(&error.to_string()))
    }

    pub fn evidence(&self, observation: &str, work: Option<String>) -> Result<String, JsValue> {
        if let Some(cut) = self.0.call_cut() {
            return throw_call_cut(cut);
        }
        let observation: ObservationEvidence =
            serde_json::from_str(observation).map_err(JsError::from)?;
        let mut evidence = self.0.evidence(observation);
        evidence.work = work
            .as_deref()
            .map(serde_json::from_str::<RuntimeWorkPolicy>)
            .transpose()
            .map_err(JsError::from)?;
        if !evidence.is_valid() {
            return Err(JsError::new("Invalid runtime mutation evidence").into());
        }
        Ok(serde_json::to_string(&evidence).map_err(JsError::from)?)
    }

    pub fn choose(
        &mut self,
        site: &str,
        original: bool,
        replacement: bool,
    ) -> Result<bool, JsValue> {
        comparison_result(self.0.try_choose(site, original, replacement))
    }

    #[wasm_bindgen(js_name = compareNumbers)]
    pub fn compare_numbers(
        &mut self,
        site: &str,
        operator: &str,
        left: f64,
        right: f64,
    ) -> Result<bool, JsValue> {
        let operator = match operator {
            "<" => Comparison::Less,
            "<=" => Comparison::LessEqual,
            ">" => Comparison::Greater,
            ">=" => Comparison::GreaterEqual,
            "==" => Comparison::Equal,
            "!=" => Comparison::NotEqual,
            _ => return Err(JsError::new("Unknown mutation comparison operator").into()),
        };
        comparison_result(self.0.try_compare(site, operator, left.partial_cmp(&right)))
    }

    pub fn count(&self, site: &str) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.0.count(site))?)
    }
}

fn comparison_result(result: Result<bool, Box<CallCut>>) -> Result<bool, JsValue> {
    match result {
        Ok(value) => Ok(value),
        Err(cut) => throw_call_cut(&cut),
    }
}

fn throw_call_cut<T>(cut: &CallCut) -> Result<T, JsValue> {
    let encoded = serde_json::to_string(cut).map_err(JsError::from)?;
    let error = js_sys::Error::new("Runtime comparison budget exceeded");
    error.set_name("RuntimeCallCut");
    js_sys::Reflect::set(
        &error,
        &JsValue::from_str("receiptJson"),
        &JsValue::from_str(&encoded),
    )?;
    Err(error.into())
}

#[wasm_bindgen(js_name = calibrateRuntimeCallBudgets)]
pub fn calibrate_runtime_call_budgets(source: &str) -> Result<String, JsError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        site: String,
        first: Vec<RuntimeEvidence>,
        repeat: Vec<RuntimeEvidence>,
    }

    let request: Request = serde_json::from_str(source)?;
    let first = index_runtime_evidence(request.first)?;
    let repeat = index_runtime_evidence(request.repeat)?;
    Ok(serde_json::to_string(&call_budgets(
        &request.site,
        &first,
        &repeat,
    ))?)
}

#[wasm_bindgen(js_name = validateRuntimeCallCut)]
pub fn validate_runtime_call_cut(source: &str) -> Result<bool, JsError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        cut: CallCut,
        budgets: Vec<CallBudget>,
    }

    let request: Request = serde_json::from_str(source)?;
    Ok(validates_call_cut(&request.cut, &request.budgets))
}

#[wasm_bindgen(js_name = classifyRuntimeEvidence)]
pub fn classify_runtime_evidence(source: &str) -> Result<String, JsError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        site: String,
        first: Vec<RuntimeEvidence>,
        repeat: Vec<RuntimeEvidence>,
        mutant: Vec<RuntimeEvidence>,
    }

    let request: Request = serde_json::from_str(source)?;
    if request.site.trim().is_empty() {
        return Err(JsError::new("The runtime mutation site must be nonempty"));
    }
    let first = index_runtime_evidence(request.first)?;
    let repeat = index_runtime_evidence(request.repeat)?;
    let mutant = index_runtime_evidence(request.mutant)?;
    Ok(serde_json::to_string(&classify_runtime(
        &request.site,
        &first,
        &repeat,
        &mutant,
    ))?)
}
