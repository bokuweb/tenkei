use serde::Deserialize;
use wasm_bindgen::prelude::*;

use crate::evidence::ObservationEvidence;
use crate::mutation::{
    Comparison, MutationSwitch as CoreSwitch, RuntimeEvidence, RuntimeWorkPolicy, classify_runtime,
    index_runtime_evidence,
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

    pub fn evidence(&self, observation: &str, work: Option<String>) -> Result<String, JsError> {
        let observation: ObservationEvidence = serde_json::from_str(observation)?;
        let mut evidence = self.0.evidence(observation);
        evidence.work = work
            .as_deref()
            .map(serde_json::from_str::<RuntimeWorkPolicy>)
            .transpose()?;
        if !evidence.is_valid() {
            return Err(JsError::new("Invalid runtime mutation evidence"));
        }
        Ok(serde_json::to_string(&evidence)?)
    }

    pub fn choose(&mut self, site: &str, original: bool, replacement: bool) -> bool {
        self.0.choose(site, original, replacement)
    }

    #[wasm_bindgen(js_name = compareNumbers)]
    pub fn compare_numbers(
        &mut self,
        site: &str,
        operator: &str,
        left: f64,
        right: f64,
    ) -> Result<bool, JsError> {
        let operator = match operator {
            "<" => Comparison::Less,
            "<=" => Comparison::LessEqual,
            ">" => Comparison::Greater,
            ">=" => Comparison::GreaterEqual,
            "==" => Comparison::Equal,
            "!=" => Comparison::NotEqual,
            _ => return Err(JsError::new("Unknown mutation comparison operator")),
        };
        Ok(self.0.compare(site, operator, left.partial_cmp(&right)))
    }

    pub fn count(&self, site: &str) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.0.count(site))?)
    }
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
