use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use crate::evidence::{ObservationEvidence, ObservationRoute};
use crate::mutation::{
    AggregateWork as CoreAggregateWork, CallBudget, CallCut, CallCutJudgment, CallPlan, Comparison,
    DescendantMergeError, MutationSwitch as CoreSwitch, RuntimeEvidence, RuntimeWorkPolicy,
    TestCallMeter as CoreTestCallMeter, call_budgets, classify_runtime, index_runtime_evidence,
    runtime_route_work,
};

#[wasm_bindgen]
pub struct TestCallMeter(CoreTestCallMeter);

#[wasm_bindgen]
impl TestCallMeter {
    #[wasm_bindgen(constructor)]
    pub fn new(budget: &str) -> Result<TestCallMeter, JsError> {
        let budget = serde_json::from_str(budget)?;
        CoreTestCallMeter::new(budget)
            .map(Self)
            .map_err(|error| JsError::new(&error.to_string()))
    }
}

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

    #[wasm_bindgen(js_name = enableTestCallBudget)]
    pub fn enable_test_call_budget(
        &mut self,
        key: &str,
        meter: &TestCallMeter,
    ) -> Result<(), JsError> {
        let key = serde_json::from_str(key)?;
        self.0
            .enable_test_call_budget(key, &meter.0)
            .map_err(|error| JsError::new(&error.to_string()))
    }

    #[wasm_bindgen(js_name = enableProgressTracking)]
    pub fn enable_progress_tracking(&mut self, key: &str) -> Result<(), JsError> {
        let key = serde_json::from_str(key)?;
        self.0
            .enable_progress_tracking(key)
            .map_err(|error| JsError::new(&error.to_string()))
    }

    pub fn evidence(
        &self,
        observation: &str,
        work: Option<String>,
        clocked: Option<bool>,
    ) -> Result<String, JsValue> {
        if let Some(cut) = self.0.call_cut() {
            return throw_call_cut(cut, self.0.call_cut_clocked());
        }
        let observation: ObservationEvidence =
            serde_json::from_str(observation).map_err(JsError::from)?;
        let mut evidence = self.0.evidence(observation);
        evidence.clocked |= clocked.unwrap_or_default();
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
        let result = self.0.try_choose(site, original, replacement);
        comparison_result(result, &self.0)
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
        let result = self.0.try_compare(site, operator, left.partial_cmp(&right));
        comparison_result(result, &self.0)
    }

    pub fn count(&self, site: &str) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.0.count(site))?)
    }

    #[wasm_bindgen(js_name = descendantCounts)]
    pub fn descendant_counts(&self) -> Result<String, JsValue> {
        if let Some(cut) = self.0.call_cut() {
            return throw_call_cut(cut, self.0.call_cut_clocked());
        }
        Ok(serde_json::to_string(&self.0.descendant_counts()).map_err(JsError::from)?)
    }

    #[wasm_bindgen(js_name = completedDescendantCounts)]
    pub fn completed_descendant_counts(&self) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.0.descendant_counts())?)
    }

    #[wasm_bindgen(js_name = validateDescendantSnapshot)]
    pub fn validate_descendant_snapshot(
        &self,
        current: &str,
        previous: Option<String>,
    ) -> Result<(), JsError> {
        let current = serde_json::from_str(current)?;
        let previous = previous.as_deref().map(serde_json::from_str).transpose()?;
        self.0
            .validate_descendant_snapshot(current, previous.as_ref())
            .map_err(|error| JsError::new(&error.to_string()))
    }

    #[wasm_bindgen(js_name = mergeDescendantCutoff)]
    pub fn merge_descendant_cutoff(
        &mut self,
        current: &str,
        previous: Option<String>,
        cut: &str,
        forwarded: Option<bool>,
    ) -> Result<(), JsValue> {
        let current = serde_json::from_str(current).map_err(JsError::from)?;
        let previous = previous
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(JsError::from)?;
        let cut = serde_json::from_str(cut).map_err(JsError::from)?;
        let result = if forwarded.unwrap_or_default() {
            self.0
                .try_merge_forwarded_descendant_cutoff(current, previous.as_ref(), &cut)
        } else {
            self.0
                .try_merge_descendant_cutoff(current, previous.as_ref(), &cut)
        };
        descendant_merge_result(result, &self.0)
    }

    #[wasm_bindgen(js_name = mergeDescendantCounts)]
    pub fn merge_descendant_counts(&mut self, batch: &str) -> Result<(), JsValue> {
        self.merge_descendant_snapshot(batch, None)
    }

    #[wasm_bindgen(js_name = mergeDescendantSnapshot)]
    pub fn merge_descendant_snapshot(
        &mut self,
        current: &str,
        previous: Option<String>,
    ) -> Result<(), JsValue> {
        let current = serde_json::from_str(current).map_err(JsError::from)?;
        let previous = previous
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(JsError::from)?;
        let result = self
            .0
            .try_merge_descendant_snapshot(current, previous.as_ref());
        descendant_merge_result(result, &self.0)
    }
}

fn descendant_merge_result(
    result: Result<(), DescendantMergeError>,
    switch: &CoreSwitch,
) -> Result<(), JsValue> {
    match result {
        Ok(()) => Ok(()),
        Err(DescendantMergeError::Invalid(error)) => Err(JsError::new(&error.to_string()).into()),
        Err(DescendantMergeError::CallCut(cut)) => throw_call_cut(&cut, switch.call_cut_clocked()),
    }
}

fn comparison_result(
    result: Result<bool, Box<CallCut>>,
    switch: &CoreSwitch,
) -> Result<bool, JsValue> {
    match result {
        Ok(value) => Ok(value),
        Err(cut) => throw_call_cut(&cut, switch.call_cut_clocked()),
    }
}

fn throw_call_cut<T>(cut: &CallCut, clocked: bool) -> Result<T, JsValue> {
    let encoded = serde_json::to_string(cut).map_err(JsError::from)?;
    let error = js_sys::Error::new("Runtime comparison budget exceeded");
    error.set_name("RuntimeCallCut");
    js_sys::Reflect::set(
        &error,
        &JsValue::from_str("receiptJson"),
        &JsValue::from_str(&encoded),
    )?;
    if clocked {
        js_sys::Reflect::set(&error, &JsValue::from_str("clocked"), &JsValue::TRUE)?;
    }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeCallCutRequest {
    cut: CallCut,
    budgets: CallPlan,
    #[serde(default)]
    clocked: bool,
}

#[wasm_bindgen(js_name = validateRuntimeCallCut)]
pub fn validate_runtime_call_cut(source: &str) -> Result<bool, JsError> {
    let request: RuntimeCallCutRequest = serde_json::from_str(source)?;
    Ok(request.budgets.judge_cut(&request.cut, request.clocked) == Some(CallCutJudgment::Caught))
}

#[wasm_bindgen(js_name = matchRuntimeCallCut)]
pub fn match_runtime_call_cut(source: &str) -> Result<bool, JsError> {
    let request: RuntimeCallCutRequest = serde_json::from_str(source)?;
    Ok(request
        .budgets
        .judge_cut(&request.cut, request.clocked)
        .is_some())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeEvidenceRequest {
    site: String,
    first: Vec<RuntimeEvidence>,
    repeat: Vec<RuntimeEvidence>,
    mutant: Vec<RuntimeEvidence>,
}

#[wasm_bindgen(js_name = classifyRuntimeEvidence)]
pub fn classify_runtime_evidence(source: &str) -> Result<String, JsError> {
    let request: RuntimeEvidenceRequest = serde_json::from_str(source)?;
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

#[wasm_bindgen(js_name = runtimeRouteWork)]
pub fn completed_runtime_route_work(source: &str) -> Result<String, JsError> {
    #[derive(Serialize)]
    struct Work {
        key: ObservationRoute,
        calls: String,
    }

    let request: RuntimeEvidenceRequest = serde_json::from_str(source)?;
    let first = index_runtime_evidence(request.first)?;
    let repeat = index_runtime_evidence(request.repeat)?;
    let mutant = index_runtime_evidence(request.mutant)?;
    let rows: Vec<_> = runtime_route_work(&request.site, &first, &repeat, &mutant)
        .into_iter()
        .map(|row| Work {
            key: row.key,
            calls: row.calls.to_string(),
        })
        .collect();
    Ok(serde_json::to_string(&rows)?)
}

#[wasm_bindgen]
pub struct AggregateWork(CoreAggregateWork);

fn work_count(value: &str) -> Result<u128, JsError> {
    value
        .parse()
        .map_err(|_| JsError::new("Work counts must be unsigned 128-bit integers"))
}

#[wasm_bindgen]
impl AggregateWork {
    #[wasm_bindgen(constructor)]
    pub fn new(clean_owner_maxima: &str) -> Result<AggregateWork, JsError> {
        let maxima: Vec<String> = serde_json::from_str(clean_owner_maxima)?;
        let maxima = maxima
            .iter()
            .map(|value| work_count(value))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self(CoreAggregateWork::from_owner_maxima(maxima)))
    }

    #[wasm_bindgen(getter)]
    pub fn limit(&self) -> String {
        self.0.limit().to_string()
    }

    #[wasm_bindgen(getter)]
    pub fn counted(&self) -> String {
        self.0.counted().to_string()
    }

    pub fn charge(&mut self, calls: &str) -> Result<bool, JsError> {
        Ok(self.0.charge(work_count(calls)?))
    }
}

#[wasm_bindgen(js_name = planMutationReplays)]
pub fn plan_mutation_replays(input: &str) -> Result<String, JsError> {
    let coverage: crate::mutation::MutationCoverage = serde_json::from_str(input)?;
    let plan = coverage.replay_plan().map_err(JsError::new)?;
    Ok(serde_json::to_string(&plan)?)
}

#[wasm_bindgen(js_name = mutationEffectDifference)]
pub fn mutation_effect_difference(expected: &str, actual: &str) -> Result<String, JsError> {
    let expected: Vec<String> = serde_json::from_str(expected)?;
    let actual: Vec<String> = serde_json::from_str(actual)?;
    Ok(serde_json::to_string(
        &crate::mutation::EffectDifference::between(&expected, &actual),
    )?)
}
