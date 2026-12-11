use serde::{Deserialize, Serialize, de::Error as _};
use serde_json::Value;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub command: Value,
    pub expected: Value,
}

#[derive(Deserialize)]
struct Trace {
    #[serde(rename = "#meta")]
    meta: Metadata,
    states: Vec<State>,
}

#[derive(Deserialize)]
struct Metadata {
    format: String,
    status: String,
}

#[derive(Deserialize)]
struct State {
    command: Value,
    observation: Value,
}

pub fn read_trace(source: &str) -> serde_json::Result<Vec<Step>> {
    let trace: Trace = serde_json::from_str(source)?;
    if trace.meta.format != "ITF" || trace.meta.status != "ok" {
        return Err(serde_json::Error::custom(
            "expected a successful Quint ITF trace",
        ));
    }
    if trace.states.is_empty() {
        return Err(serde_json::Error::custom("trace has no initial state"));
    }

    trace
        .states
        .into_iter()
        .enumerate()
        .map(|(index, state)| {
            let project = |field, value| {
                normalize(value).map_err(|error| {
                    serde_json::Error::custom(format_args!("step {index} {field}: {error}"))
                })
            };
            Ok(Step {
                command: project("command", state.command)?,
                expected: project("observation", state.observation)?,
            })
        })
        .collect()
}

fn normalize(value: Value) -> Result<Value, String> {
    match value {
        Value::Object(mut fields) => {
            if fields.len() == 1 {
                if let Some(integer) = fields.remove("#bigint") {
                    return normalize_integer(integer);
                }
                if let Some(tuple) = fields.remove("#tup") {
                    if !tuple.is_array() {
                        return Err("expected an ITF tuple array".into());
                    }
                    return normalize(tuple);
                }
            }
            if let Some(tag) = fields.keys().find(|key| key.starts_with('#')) {
                return Err(format!("unsupported ITF representation {tag}"));
            }
            fields
                .into_iter()
                .map(|(key, value)| Ok((key, normalize(value)?)))
                .collect::<Result<_, _>>()
                .map(Value::Object)
        }
        Value::Array(items) => items
            .into_iter()
            .map(normalize)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Value::Number(ref number) => {
            if number.as_i64().is_some_and(is_safe_integer) {
                Ok(value)
            } else {
                Err("expected a safe JSON integer".into())
            }
        }
        _ => Ok(value),
    }
}

fn normalize_integer(value: Value) -> Result<Value, String> {
    if let Value::String(digits) = value
        && let Ok(number) = digits.parse::<i64>()
        && is_safe_integer(number)
        && digits == number.to_string()
    {
        return Ok(number.into());
    }
    Err("expected a canonical, safe ITF integer".into())
}

fn is_safe_integer(number: i64) -> bool {
    (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&number)
}
