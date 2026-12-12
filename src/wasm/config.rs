use std::collections::BTreeMap;

use serde::Deserialize;
use wasm_bindgen::prelude::*;

use crate::config::Settings;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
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
    let settings = Settings::new(
        input.prefix.as_deref().unwrap_or("ORACLE"),
        registry.as_deref(),
        &retired,
    )?;
    let config = settings.read(|name| input.environment.get(name).cloned())?;
    Ok(serde_json::to_string(&config)?)
}
