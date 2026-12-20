use std::collections::BTreeMap;

use serde::Deserialize;
use wasm_bindgen::prelude::*;

use crate::config::{ConfigError, Settings};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default)]
    oracle_messages: bool,
    prefix: Option<String>,
    registry: Option<Vec<String>>,
    #[serde(default)]
    retired: Vec<String>,
    environment: BTreeMap<String, String>,
}

#[wasm_bindgen(js_name = readOracleConfig)]
pub fn read_oracle_config(source: &str) -> Result<String, JsError> {
    let input: Input = serde_json::from_str(source)?;
    let registry = input
        .registry
        .as_ref()
        .map(|ids| ids.iter().map(String::as_str).collect::<Vec<_>>());
    let retired: Vec<_> = input.retired.iter().map(String::as_str).collect();
    let prefix = input.prefix.as_deref().unwrap_or("ORACLE");
    let message = |error: ConfigError| {
        if !input.oracle_messages {
            return JsError::from(error);
        }
        match error {
            ConfigError::InvalidPrefix(_) => JsError::new("envPrefix must be an upper-case name"),
            ConfigError::DuplicateProperty(id) => {
                JsError::new(&format!("duplicate oracle property: {id}"))
            }
            ConfigError::UnknownProperty(id) => {
                JsError::new(&format!("unknown oracle property: {id}"))
            }
            ConfigError::RetiredVariables(names) => JsError::new(&format!(
                "Retired oracle replay variables are set: {}. Use {prefix}_SEED, {prefix}_PATH, \
                 {prefix}_PROPERTY, and {prefix}_UNIT to select a replay, and {prefix}_RUNS_MULTIPLIER to scale run counts.",
                names.join(", ")
            )),
            other => JsError::from(other),
        }
    };
    let settings = Settings::new(prefix, registry.as_deref(), &retired).map_err(message)?;
    let config = settings
        .read(|name| input.environment.get(name).cloned())
        .map_err(message)?;
    Ok(serde_json::to_string(&config)?)
}
