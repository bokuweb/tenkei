use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Serialize, PartialEq)]
pub struct Change {
    pub law: String,
    pub field: String,
    pub before: Value,
    pub after: Value,
}

fn laws(input: &Value) -> Result<BTreeMap<(&str, &str), &Value>, String> {
    let mut laws = BTreeMap::new();
    for row in input.as_array().ok_or("Expected an array of laws")? {
        let text = |key: &str| {
            row[key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("Missing law {key}"))
        };
        let id = text("id")?;
        let file = text("file")?;
        text("authority")?;
        let count = row["histories"]
            .as_u64()
            .or_else(|| row["histories"]["runs"].as_u64());
        if count.unwrap_or(0) == 0 || laws.insert((file, id), row).is_some() {
            return Err(format!("Invalid budget or duplicate law {file} {id}"));
        }
    }
    if laws.is_empty() {
        return Err("Empty law manifest".into());
    }
    Ok(laws)
}

fn preserves(field: &str, before: &Value, after: &Value) -> bool {
    if before == after {
        return true;
    }
    if let (Some(a), Some(b)) = (before.as_array(), after.as_array()) {
        return a.iter().all(|v| b.contains(v));
    }
    match field {
        "histories" => {
            let count = |v: &Value| v.as_u64().or_else(|| v["runs"].as_u64());
            before.is_object() == after.is_object() && count(after) >= count(before)
        }
        "workRatio" => matches!((before.as_f64(), after.as_f64()), (Some(a), Some(b)) if b <= a),
        _ => false,
    }
}

pub fn law_changes(base: &Value, current: &Value) -> Result<Vec<Change>, String> {
    let current = laws(current)?;
    let mut changes = Vec::new();
    for ((file, id), row) in laws(base)? {
        let law = format!("{file}#{id}");
        let Some(next) = current.get(&(file, id)) else {
            changes.push(Change {
                law,
                field: "removed".into(),
                before: row.clone(),
                after: Value::Null,
            });
            continue;
        };
        for (field, before) in row.as_object().unwrap() {
            let after = &next[field];
            if !preserves(field, before, after) {
                changes.push(Change {
                    law: law.clone(),
                    field: field.clone(),
                    before: before.clone(),
                    after: after.clone(),
                });
            }
        }
    }
    Ok(changes)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct RegressionCase {
    pub version: u32,
    pub property: String,
    pub file: String,
    pub original: Value,
    pub reduced: Value,
    pub witness: CaseWitness,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CaseWitness {
    pub law: String,
    pub checkpoint: String,
    pub difference: String,
}

impl RegressionCase {
    pub fn parse(json: &str) -> Result<Self, String> {
        let case: Self = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if case.version != 1
            || [
                &case.property,
                &case.file,
                &case.witness.law,
                &case.witness.checkpoint,
                &case.witness.difference,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err("Invalid regression case or unsupported version".into());
        }
        Ok(case)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stricter_budgets_and_added_states_preserve_the_contract() {
        let base = json!([{"id":"one","file":"a","authority":"policy","histories":{"runs":10},"workRatio":2,"states":["open"]}]);
        let mut next = base.clone();
        next[0]["histories"]["runs"] = json!(20);
        next[0]["workRatio"] = json!(1);
        next[0]["states"] = json!(["open", "closed"]);
        assert!(law_changes(&base, &next).unwrap().is_empty());
        assert_eq!(law_changes(&next, &base).unwrap().len(), 3);
        assert!(law_changes(&base, &json!([])).is_err());
        assert!(law_changes(&base, &json!([base[0], base[0]])).is_err());
    }

    #[test]
    fn case_preserves_the_reduced_input_without_a_generator() {
        let example = r#"{"version":1,"property":"order","file":"order.test.js","original":[1,1,2],"reduced":[1,1],"witness":{"law":"order","checkpoint":"retry","difference":"duplicate"}}"#;
        assert_eq!(
            RegressionCase::parse(example).unwrap().reduced,
            json!([1, 1])
        );
        assert!(RegressionCase::parse(&example.replace("reduced", "removed")).is_err());
    }
}
