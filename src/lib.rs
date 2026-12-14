pub mod campaign;
pub mod config;
pub mod conformance;
pub mod evidence;

mod itf;
pub mod mutation;
pub mod probe;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod process;
#[cfg(not(target_arch = "wasm32"))]
pub mod quint;
pub mod registry;
#[cfg(not(target_arch = "wasm32"))]
pub mod replay_guard;
pub mod runtime;
pub mod schedule;
pub mod verification;

#[cfg(all(feature = "wasm", target_arch = "wasm32"))]
mod wasm;

use std::collections::BTreeSet;

pub use itf::{Step, read_counterexample_trace, read_trace};
use serde::{Deserialize, Serialize, de::Error as _};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mismatch {
    pub law: String,
    pub step: usize,
    pub path: String,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected: Option<Value>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub actual: Option<Value>,
}

// Only an absent field uses the default None. JSON null is an observed value.
fn present_value<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(input).map(Some)
}

pub fn compare(law: &str, expected: &[Value], actual: &[Value]) -> Result<(), Mismatch> {
    for step in 0..expected.len().max(actual.len()) {
        if let Some(difference) = difference(expected.get(step), actual.get(step)) {
            return Err(Mismatch {
                law: law.into(),
                step,
                path: difference.path,
                expected: difference.expected.cloned(),
                actual: difference.actual.cloned(),
            });
        }
    }
    Ok(())
}

pub fn compare_json(source: &str) -> serde_json::Result<Option<Mismatch>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Comparison {
        law: String,
        expected: Vec<Value>,
        actual: Vec<Value>,
    }

    let input: Comparison = serde_json::from_str(source)?;
    if input.law.trim().is_empty() {
        return Err(serde_json::Error::custom("law must be nonblank"));
    }
    if input.expected.is_empty() {
        return Err(serde_json::Error::custom(
            "expected observations must include the initial state",
        ));
    }

    Ok(compare(&input.law, &input.expected, &input.actual).err())
}

struct Difference<'a> {
    path: String,
    expected: Option<&'a Value>,
    actual: Option<&'a Value>,
}

impl Difference<'_> {
    fn under(mut self, segment: &str) -> Self {
        let escaped = segment.replace('~', "~0").replace('/', "~1");
        self.path.insert_str(0, &format!("/{escaped}"));
        self
    }
}

fn difference<'a>(
    expected: Option<&'a Value>,
    actual: Option<&'a Value>,
) -> Option<Difference<'a>> {
    match (expected, actual) {
        (Some(Value::Object(expected)), Some(Value::Object(actual))) => expected
            .keys()
            .chain(actual.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .find_map(|key| {
                difference(expected.get(key), actual.get(key)).map(|diff| diff.under(key))
            }),
        (Some(Value::Array(expected)), Some(Value::Array(actual))) => {
            (0..expected.len().max(actual.len())).find_map(|index| {
                difference(expected.get(index), actual.get(index))
                    .map(|diff| diff.under(&index.to_string()))
            })
        }
        _ if expected == actual => None,
        _ => Some(Difference {
            path: String::new(),
            expected,
            actual,
        }),
    }
}
