use wasm_bindgen::prelude::*;

#[wasm_bindgen(js_name = oracleRandomWord)]
pub fn oracle_random_word(seed: i32, index: u32) -> u32 {
    let key = (u64::from(seed as u32) << 32) | u64::from(index);
    (crate::schedule::shuffled(key) >> 32) as u32
}

#[wasm_bindgen(js_name = oracleBoundedWord)]
pub fn oracle_bounded_word(word: u32, size: f64) -> Result<Option<u32>, JsError> {
    const RANGE: u64 = 1 << 32;
    if size.fract() != 0.0 || !(1.0..=RANGE as f64).contains(&size) {
        return Err(JsError::new("Expected an integer size from 1 through 2^32"));
    }
    let size = size as u64;
    let value = u64::from(word);
    Ok((value < RANGE - RANGE % size).then_some((value % size) as u32))
}

#[wasm_bindgen(js_name = oracleShrinkInteger)]
pub fn oracle_shrink_integer(value: f64, target: f64) -> Result<Vec<f64>, JsError> {
    if ![value, target]
        .into_iter()
        .all(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0)
    {
        return Err(JsError::new("Expected safe integer shrink bounds"));
    }
    let value = value as i64;
    let mut delta = value - target as i64;
    let mut candidates = Vec::new();
    while delta != 0 {
        candidates.push((value - delta) as f64);
        delta /= 2;
    }
    Ok(candidates)
}

use std::collections::BTreeSet;

#[wasm_bindgen]
pub struct LawCoverage {
    declared: BTreeSet<String>,
    missing: BTreeSet<String>,
    pending: BTreeSet<String>,
}

fn names(items: Vec<String>) -> Result<BTreeSet<String>, JsError> {
    let mut names = BTreeSet::new();
    for name in items {
        if name.trim().is_empty() || !names.insert(name.clone()) {
            return Err(JsError::new(&format!("Empty or duplicate name: {name}")));
        }
    }
    Ok(names)
}

#[wasm_bindgen]
impl LawCoverage {
    #[wasm_bindgen(constructor)]
    pub fn new(
        required: Vec<String>,
        measured: Vec<String>,
        faults: Vec<String>,
    ) -> Result<LawCoverage, JsError> {
        let declared = names(required.iter().cloned().chain(measured).collect())?;
        Ok(Self {
            declared,
            missing: required.into_iter().collect(),
            pending: names(faults)?,
        })
    }

    pub fn observe(&mut self, reached: Vec<String>, enters: Vec<String>) -> Result<(), JsError> {
        let reached: BTreeSet<_> = reached.into_iter().collect();
        if let Some(name) = reached.difference(&self.declared).next() {
            return Err(JsError::new(&format!("Undeclared state {name}")));
        }
        for name in enters {
            if !reached.contains(&name) {
                return Err(JsError::new(&format!("History did not enter {name}")));
            }
        }
        self.missing.retain(|name| !reached.contains(name));
        Ok(())
    }

    pub fn pending(&self, name: &str) -> bool {
        self.pending.contains(name)
    }

    pub fn calibrated(&mut self, name: &str) {
        self.pending.remove(name);
    }

    pub fn finish(&self, id: &str) -> Result<(), JsError> {
        if let Some(name) = self.missing.first() {
            return Err(JsError::new(&format!("{id} never entered {name}")));
        }
        if let Some(name) = self.pending.first() {
            return Err(JsError::new(&format!("{id} never calibrated {name}")));
        }
        Ok(())
    }
}
