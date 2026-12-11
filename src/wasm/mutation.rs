use wasm_bindgen::prelude::*;

use crate::mutation::{Comparison, MutationSwitch as CoreSwitch};

#[wasm_bindgen]
pub struct MutationSwitch(CoreSwitch);

#[wasm_bindgen]
impl MutationSwitch {
    #[wasm_bindgen(constructor)]
    pub fn new(active: Option<String>) -> Self {
        Self(CoreSwitch::new(active))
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
