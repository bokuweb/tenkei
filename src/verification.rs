pub mod delivery;
pub mod isolation;
pub mod paired;
pub mod serial;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize, PartialEq)]
pub struct Change {
    pub law: String,
    pub field: String,
    pub before: Value,
    pub after: Value,
}

const COVERAGE_FIELDS: [(&str, &str); 3] = [
    ("states", "stateIds"),
    ("transitions", "transitionIds"),
    ("distinctHistories", "historyIds"),
];

fn validate_conformance(value: &Value) -> Result<(), String> {
    let has_ids = COVERAGE_FIELDS
        .iter()
        .any(|(_, key)| value.get(key).is_some());
    for (count, key) in COVERAGE_FIELDS {
        // Earlier manifests recorded only states and transitions.
        if key == "historyIds" && value.get(count).is_none() && value.get(key).is_none() {
            continue;
        }
        let total = value[count]
            .as_u64()
            .ok_or_else(|| format!("Invalid {count}"))?;
        if key == "historyIds" && (total == 0 || value.get(key).is_none()) {
            return Err("Expected nonempty historyIds".into());
        }
        if !has_ids {
            continue;
        }
        let ids = value[key]
            .as_array()
            .ok_or_else(|| format!("Missing {key}"))?;
        if ids.len() as u64 != total {
            return Err(format!("{key} length does not match {count}"));
        }
        if !crate::conformance::valid_coverage_ids(
            ids.iter().map(|value| value.as_str().unwrap_or_default()),
        ) {
            return Err(format!("Expected sorted, distinct SHA-256 IDs in {key}"));
        }
    }
    Ok(())
}

fn conformance_changes(law: &str, before: &Value, after: &Value, changes: &mut Vec<Change>) {
    let mut changed = |field: &str, before: Value, after: Value| {
        changes.push(Change {
            law: law.into(),
            field: format!("conformance.{field}"),
            before,
            after,
        })
    };
    for (count, key) in COVERAGE_FIELDS {
        if before.get(key).is_none() {
            if before[count].as_u64() > after[count].as_u64() {
                changed(count, before[count].clone(), after[count].clone());
            }
            continue;
        }
        if after.get(key).is_none() {
            changed(key, before[key].clone(), Value::Null);
            continue;
        }
        let old = coverage_ids(&before[key]);
        let new = coverage_ids(&after[key]);
        if !old.is_subset(&new) {
            changed(
                key,
                serde_json::json!(old.difference(&new).collect::<Vec<_>>()),
                serde_json::json!(new.difference(&old).collect::<Vec<_>>()),
            );
        }
    }
    for (field, value) in before.as_object().unwrap() {
        if !COVERAGE_FIELDS
            .iter()
            .any(|(count, key)| field == count || field == key)
            && value != &after[field]
        {
            changed(field, value.clone(), after[field].clone());
        }
    }
}

fn coverage_ids(value: &Value) -> BTreeSet<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect()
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
        if let Some(coverage) = row.get("conformance") {
            validate_conformance(coverage)
                .map_err(|err| format!("{file}#{id} conformance: {err}"))?;
        }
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
            if field == "conformance" && before != after && !after.is_null() {
                conformance_changes(&law, before, after, &mut changes);
            } else if !preserves(field, before, after) {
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

    fn manifest(coverage: Value) -> Value {
        json!([{"id":"stock","file":"a","authority":"stock.qnt","histories":1,"conformance":coverage}])
    }

    #[test]
    fn conformance_preserves_reviewed_ids_and_reports_only_the_delta() {
        let (a, b, c) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
        let base =
            manifest(json!({"states":1,"transitions":2,"stateIds":[a],"transitionIds":[a,b]}));
        let more =
            manifest(json!({"states":2,"transitions":3,"stateIds":[a,b],"transitionIds":[a,b,c]}));
        assert!(law_changes(&base, &more).unwrap().is_empty());
        let mut swapped = base.clone();
        swapped[0]["conformance"]["transitionIds"][1] = json!(c);
        let changes = law_changes(&base, &swapped).unwrap();
        assert_eq!(
            changes,
            [Change {
                law: "a#stock".into(),
                field: "conformance.transitionIds".into(),
                before: json!([b]),
                after: json!([c]),
            }]
        );
        swapped[0]["conformance"]["stateIds"][0] = json!(b);
        assert_eq!(law_changes(&base, &swapped).unwrap().len(), 2);
        assert_eq!(law_changes(&more, &base).unwrap().len(), 2);
        let mut reviewed = base.clone();
        reviewed[0]["conformance"]["policy"] = json!("required");
        let changes = law_changes(&reviewed, &more).unwrap();
        assert_eq!(changes[0].field, "conformance.policy");
    }

    #[test]
    fn history_coverage_upgrades_once_and_rejects_removal_or_invalid_ids() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let legacy =
            manifest(json!({"states":1,"transitions":0,"stateIds":[a],"transitionIds":[]}));
        let with_histories = |count, ids: Value| {
            let mut next = legacy.clone();
            next[0]["conformance"]["distinctHistories"] = json!(count);
            next[0]["conformance"]["historyIds"] = ids;
            next
        };
        let reviewed = with_histories(1, json!([a]));
        let extended = with_histories(2, json!([a, b]));
        assert!(law_changes(&legacy, &reviewed).unwrap().is_empty());
        assert!(law_changes(&reviewed, &extended).unwrap().is_empty());
        assert!(!law_changes(&reviewed, &legacy).unwrap().is_empty());
        for invalid in [
            with_histories(0, json!([])),
            with_histories(2, json!([a])),
            with_histories(2, json!([a, a])),
        ] {
            assert!(law_changes(&reviewed, &invalid).is_err());
        }
    }

    #[test]
    fn conformance_upgrades_counts_without_permitting_a_downgrade() {
        let legacy = manifest(json!({"states":1,"transitions":0}));
        let protected = manifest(
            json!({"states":1,"transitions":0,"stateIds":["a".repeat(64)],"transitionIds":[]}),
        );
        assert!(law_changes(&legacy, &protected).unwrap().is_empty());
        assert!(!law_changes(&protected, &legacy).unwrap().is_empty());
        let larger = manifest(json!({"states":2,"transitions":1}));
        assert!(law_changes(&legacy, &larger).unwrap().is_empty());
        assert!(!law_changes(&larger, &protected).unwrap().is_empty());
        let mut absent = protected.clone();
        absent[0].as_object_mut().unwrap().remove("conformance");
        assert!(!law_changes(&protected, &absent).unwrap().is_empty());
    }

    #[test]
    fn conformance_rejects_invalid_coverage_on_either_side() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let base = manifest(json!({"states":2,"transitions":0}));
        for invalid in [
            json!(null),
            json!({"states":2,"transitions":-1}),
            json!({"states":2,"transitions":0,"stateIds":[a,b]}),
            json!({"states":2,"transitions":0,"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":[a,b],"transitionIds":null}),
            json!({"states":2,"transitions":0,"stateIds":[a],"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":[a,a],"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":[b,a],"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":[a,"z".repeat(64)],"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":["A".repeat(64),b],"transitionIds":[]}),
            json!({"states":2,"transitions":0,"stateIds":["a",b],"transitionIds":[]}),
        ] {
            let malformed = manifest(invalid);
            assert!(law_changes(&base, &malformed).is_err(), "{malformed}");
            assert!(law_changes(&malformed, &base).is_err(), "{malformed}");
        }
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
