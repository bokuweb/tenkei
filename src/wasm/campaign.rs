use std::collections::BTreeMap;

use js_sys::{AggregateError, Array, Error, Function, JSON, JsString, Promise, Reflect, Set};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::campaign::{
    AsyncDriver, FailureReplayArtifact, History, ModelPlan, Observation, ReplayArtifact,
    ReplayHistory, Witness, calibrate_trace_with_async_model, calibrate_with_async_model,
    evaluate_with_async_model, replay_failure_with_async_model, replay_with_async_model,
    run_campaign_with_async_model, shrink_failure_with_async_model, shrink_with_async_model,
    verify_determinism_with_async_model,
};

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Evaluate {
        law: String,
        history: History,
    },
    Run {
        law: String,
        histories: Vec<History>,
        required_reach: BTreeMap<String, usize>,
    },
    Calibrate {
        law: String,
        history: History,
        witness: Witness,
    },
    CalibrateTrace {
        law: String,
        history: History,
        witness: Witness,
    },
    VerifyDeterminism {
        law: String,
        history: History,
    },
    Shrink {
        law: String,
        history: History,
        budget: usize,
    },
    Replay {
        artifact: ReplayArtifact,
        which: ReplayHistory,
    },
    ShrinkFailure {
        law: String,
        history: History,
        budget: usize,
    },
    ReplayFailure {
        artifact: FailureReplayArtifact,
        which: ReplayHistory,
    },
}

fn js_message(error: JsValue) -> String {
    if let Some(error) = error.dyn_ref::<Error>() {
        error.message().into()
    } else {
        error
            .as_string()
            .unwrap_or_else(|| "JavaScript callback rejected without an Error or string".into())
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = String)]
    fn js_string(value: &JsValue) -> Result<JsString, JsValue>;
}

fn get(value: &JsValue, key: &str) -> Option<JsValue> {
    Reflect::get(value, &JsValue::from_str(key)).ok()
}

fn primary_error(mut error: JsValue) -> JsValue {
    let seen = Set::new(&JsValue::UNDEFINED);
    while error.is_instance_of::<AggregateError>() && !seen.has(&error) {
        seen.add(&error);
        let Some(errors) = get(&error, "errors").filter(Array::is_array) else {
            break;
        };
        let Some(length) = get(&errors, "length").and_then(|value| value.as_f64()) else {
            break;
        };
        if length == 0.0 {
            break;
        }
        let Some(first) = get(&errors, "0") else {
            break;
        };
        error = first;
    }
    error
}

fn detailed_js_message(error: JsValue) -> String {
    let error = primary_error(error);
    let (name, diagnostic) = if error.is_instance_of::<Error>() {
        (
            get(&error, "name")
                .filter(JsValue::is_string)
                .unwrap_or(JsValue::NULL),
            get(&error, "message")
                .unwrap_or_else(|| JsValue::from_str("Unreadable JavaScript error message")),
        )
    } else {
        (JsValue::NULL, error.clone())
    };
    let diagnostic = js_string(&diagnostic)
        .map(JsValue::from)
        .unwrap_or_else(|_| JsValue::from_str("JavaScript exception cannot be stringified"));

    // Encode directly in JS so lone UTF-16 surrogates remain distinct in the fingerprint.
    let fingerprint = Array::of3(&error.js_typeof(), &name, &diagnostic);
    JSON::stringify(&fingerprint)
        .map(|encoded| String::from(&encoded))
        .unwrap_or_else(|_| r#"["unknown",null,"Unreadable JavaScript exception"]"#.into())
}

fn callback(value: JsValue, name: &str) -> Result<Function, String> {
    value
        .dyn_into()
        .map_err(|_| format!("{name} must be a function"))
}

fn checked_json<T: DeserializeOwned>(source: &str) -> Result<T, String> {
    fn check(value: &Value) -> Result<(), String> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

        match value {
            Value::Array(values) => values.iter().try_for_each(check),
            Value::Object(values) => values.values().try_for_each(check),
            Value::Number(number)
                if number.as_f64().is_some_and(|number| {
                    number.fract() == 0.0 && number.abs() > MAX_SAFE_INTEGER
                }) =>
            {
                Err("JSON integer exceeds JavaScript's safe integer range".into())
            }
            _ => Ok(()),
        }
    }

    let value = serde_json::from_str(source).map_err(|error| error.to_string())?;
    check(&value)?;
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn callback_json<T: DeserializeOwned>(value: JsValue, name: &str) -> Result<T, String> {
    let source = value
        .as_string()
        .ok_or_else(|| format!("{name} must return a JSON string"))?;
    checked_json(&source)
}

async fn resolve(value: JsValue) -> Result<JsValue, JsValue> {
    JsFuture::from(Promise::resolve(&value)).await
}

type JsDiagnostic = fn(JsValue) -> String;

struct Driver {
    callback: Function,
    diagnostic: JsDiagnostic,
}

impl Driver {
    async fn setup(factory: &Function, diagnostic: JsDiagnostic) -> Result<Self, String> {
        let value = factory.call0(&JsValue::UNDEFINED).map_err(diagnostic)?;
        let value = resolve(value).await.map_err(diagnostic)?;
        Ok(Self {
            callback: callback(value, "driver factory result")?,
            diagnostic,
        })
    }
}

impl AsyncDriver for Driver {
    async fn drive(&mut self, command: &Value) -> Result<Observation, String> {
        let value = self
            .callback
            .call1(
                &JsValue::UNDEFINED,
                &JsValue::from_str(&command.to_string()),
            )
            .map_err(self.diagnostic)?;
        callback_json(resolve(value).await.map_err(self.diagnostic)?, "driver")
    }
}

fn encode_result<T: Serialize, E: Serialize>(result: Result<T, E>) -> String {
    match result {
        Ok(value) => json!({ "ok": true, "value": value }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
    .to_string()
}

#[wasm_bindgen(js_name = runCampaignOperation)]
pub async fn run_campaign_operation(
    source: String,
    model_callback: JsValue,
    driver_factory: JsValue,
    mutant_factory: Option<JsValue>,
    corruption_callback: Option<JsValue>,
) -> Result<String, JsError> {
    let request = checked_json(&source).map_err(|error| JsError::new(&error))?;
    let model_callback = callback(model_callback, "model").map_err(|error| JsError::new(&error))?;
    let driver_factory =
        callback(driver_factory, "driver factory").map_err(|error| JsError::new(&error))?;
    let model = async |commands: &[Value]| -> ModelPlan {
        let source = serde_json::to_string(commands).map_err(|error| error.to_string())?;
        let plan = model_callback
            .call1(&JsValue::UNDEFINED, &JsValue::from_str(&source))
            .map_err(js_message)?;
        callback_json(resolve(plan).await.map_err(js_message)?, "model")
    };
    let diagnostic: JsDiagnostic = match &request {
        Request::ShrinkFailure { .. } | Request::ReplayFailure { .. } => detailed_js_message,
        _ => js_message,
    };
    let driver = async || Driver::setup(&driver_factory, diagnostic).await;

    Ok(match request {
        Request::Evaluate { law, history } => {
            encode_result(evaluate_with_async_model(&law, &history, &model, &driver).await)
        }
        Request::Run {
            law,
            histories,
            required_reach,
        } => encode_result(
            run_campaign_with_async_model(&law, &histories, &model, &driver, &required_reach).await,
        ),
        Request::Calibrate {
            law,
            history,
            witness,
        } => {
            let mutant_factory = callback(
                mutant_factory.unwrap_or(JsValue::UNDEFINED),
                "mutant factory",
            )
            .map_err(|error| JsError::new(&error))?;
            let mutant = async || Driver::setup(&mutant_factory, js_message).await;
            encode_result(
                calibrate_with_async_model(&law, &history, &witness, &model, &driver, &mutant)
                    .await,
            )
        }
        Request::CalibrateTrace {
            law,
            history,
            witness,
        } => {
            let corrupt = callback(
                corruption_callback.unwrap_or(JsValue::UNDEFINED),
                "trace corruption",
            )
            .map_err(|error| JsError::new(&error))?;
            encode_result(
                calibrate_trace_with_async_model(
                    &law,
                    &history,
                    &witness,
                    &model,
                    &driver,
                    |trace, plan| {
                        let source = |value: serde_json::Result<String>| {
                            value
                                .map(|text| JsValue::from_str(&text))
                                .map_err(|error| error.to_string())
                        };
                        let trace = source(serde_json::to_string(trace))?;
                        let plan = source(serde_json::to_string(plan))?;
                        let value = corrupt
                            .call2(&JsValue::UNDEFINED, &trace, &plan)
                            .map_err(js_message)?;
                        if value.is_undefined() {
                            Ok(None)
                        } else {
                            callback_json(value, "trace corruption").map(Some)
                        }
                    },
                )
                .await,
            )
        }
        Request::VerifyDeterminism { law, history } => encode_result(
            verify_determinism_with_async_model(&law, &history, &model, &driver).await,
        ),
        Request::Shrink {
            law,
            history,
            budget,
        } => encode_result(shrink_with_async_model(&law, history, &model, &driver, budget).await),
        Request::Replay { artifact, which } => {
            encode_result(replay_with_async_model(&artifact, which, &model, &driver).await)
        }
        Request::ShrinkFailure {
            law,
            history,
            budget,
        } => encode_result(
            shrink_failure_with_async_model(&law, history, &model, &driver, budget).await,
        ),
        Request::ReplayFailure { artifact, which } => {
            encode_result(replay_failure_with_async_model(&artifact, which, &model, &driver).await)
        }
    })
}
