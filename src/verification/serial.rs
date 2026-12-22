//! Check if a serial execution explains the recorded reads and final state.
//!
//! Record one to eight committed transactions. Each transaction reads from
//! the state before any of its writes and applies all writes atomically.
//! Omit aborted attempts. Input order imposes no real-time constraints.
//! The check covers only the listed keys and observations. It cannot check
//! range predicates, repeated reads of a key, or intermediate writes.

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as _, MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt, mem};

type Values = BTreeMap<String, Option<u64>>;

fn values<'de, D: Deserializer<'de>>(d: D) -> Result<Values, D::Error> {
    struct UniqueKeys;

    impl<'de> Visitor<'de> for UniqueKeys {
        type Value = Values;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with distinct keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Values, A::Error> {
            let mut values = Values::new();
            while let Some((key, value)) = map.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(A::Error::custom("Duplicate key"));
                }
            }
            Ok(values)
        }
    }

    d.deserialize_map(UniqueKeys)
}

/// Deserialize directly from JSON to detect duplicate keys. Both snapshots
/// must list every key. Use an unsigned integer for a value and null for absence.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum SerialHistory {
    Committed {
        #[serde(deserialize_with = "values")]
        initial: Values,
        transactions: Vec<Transaction>,
        #[serde(rename = "final", deserialize_with = "values")]
        final_state: Values,
    },
}

/// Use an empty map for no reads or writes. A null write deletes a key.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Transaction {
    Commit {
        id: String,
        #[serde(deserialize_with = "values")]
        reads: Values,
        #[serde(deserialize_with = "values")]
        writes: Values,
    },
}

#[derive(Debug, Serialize)]
pub struct SerialReport<'a> {
    pub serializable: bool,
    /// One matching permutation of transaction IDs, or null if none exists.
    pub order: Option<Vec<&'a str>>,
}

impl SerialHistory {
    /// Search up to 8! orders. Reject malformed histories before searching.
    pub fn audit(&self) -> Result<SerialReport<'_>, &'static str> {
        let Self::Committed {
            initial,
            transactions,
            final_state,
        } = self;
        if !(1..=8).contains(&transactions.len()) {
            return Err("Expected 1 to 8 committed transactions");
        }
        if initial.keys().any(|key| key.trim().is_empty()) || initial.keys().ne(final_state.keys())
        {
            return Err("Expected the same nonblank keys in initial and final");
        }
        let mut ids = Vec::new();
        for Transaction::Commit { id, reads, writes } in transactions {
            if id.trim().is_empty() || ids.contains(&id) {
                return Err("Expected distinct nonblank transaction IDs");
            }
            ids.push(id);
            if reads
                .keys()
                .chain(writes.keys())
                .any(|key| !initial.contains_key(key))
            {
                return Err("Transaction references an unlisted key");
            }
        }

        let mut order = Vec::new();
        let serializable = search(transactions, &mut initial.clone(), final_state, &mut order);
        Ok(SerialReport {
            serializable,
            order: serializable.then_some(order),
        })
    }
}

fn search<'a>(
    transactions: &'a [Transaction],
    state: &mut Values,
    final_state: &Values,
    order: &mut Vec<&'a str>,
) -> bool {
    if order.len() == transactions.len() {
        return state == final_state;
    }
    for Transaction::Commit { id, reads, writes } in transactions {
        if order.contains(&id.as_str()) || reads.iter().any(|(key, value)| state[key] != *value) {
            continue;
        }
        let mut undo = Vec::with_capacity(writes.len());
        for (key, value) in writes {
            let previous = mem::replace(state.get_mut(key).unwrap(), *value);
            undo.push((key, previous));
        }
        order.push(id);
        if search(transactions, state, final_state, order) {
            return true;
        }
        order.pop();
        for (key, previous) in undo {
            *state.get_mut(key).unwrap() = previous;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::SerialHistory;
    use serde_json::{Value, json};

    fn audit(history: Value) -> Value {
        let history: SerialHistory = serde_json::from_value(history).unwrap();
        serde_json::to_value(history.audit().unwrap()).unwrap()
    }

    #[test]
    fn backtracks_when_a_blind_repair_must_come_last() {
        let history = json!({
            "initial": {"x": 0},
            "transactions": [
                {"id":"repair", "reads":{}, "writes":{"x":2}},
                {"id":"update", "reads":{"x":0}, "writes":{"x":1}}
            ],
            "final": {"x": 2}
        });
        assert_eq!(
            audit(history),
            json!({"serializable":true, "order":["update","repair"]})
        );
    }

    #[test]
    fn read_only_observer_cannot_see_half_an_atomic_update() {
        let mut history = json!({
            "initial": {"x":0, "y":0},
            "transactions": [
                {"id":"write", "reads":{}, "writes":{"x":1,"y":1}},
                {"id":"observe", "reads":{"x":1,"y":1}, "writes":{}}
            ],
            "final": {"x":1, "y":1}
        });
        assert_eq!(
            audit(history.clone()),
            json!({"serializable":true, "order":["write","observe"]})
        );
        history["transactions"][1]["reads"]["y"] = json!(0);
        assert_eq!(audit(history), json!({"serializable":false,"order":null}));
    }

    #[test]
    fn a_later_blind_write_cannot_repair_a_read_cycle() {
        let mut history = json!({
            "initial": {"x":0,"y":0},
            "transactions": [
                {"id":"a", "reads":{"x":0}, "writes":{"y":1}},
                {"id":"b", "reads":{"y":0}, "writes":{"x":1}}
            ],
            "final": {"x":1,"y":1}
        });
        assert_eq!(
            audit(history.clone()),
            json!({"serializable":false,"order":null})
        );
        history["transactions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"repair", "reads":{}, "writes":{"x":2,"y":2}}));
        history["final"] = json!({"x":2,"y":2});
        assert_eq!(audit(history), json!({"serializable":false,"order":null}));
    }

    #[test]
    fn deletion_is_observable_and_untouched_keys_must_match() {
        let mut history = json!({
            "initial": {"x":u64::MAX, "y":null, "z":3},
            "transactions": [
                {"id":"insert", "reads":{"x":null, "y":null}, "writes":{"y":0}},
                {"id":"delete", "reads":{"x":u64::MAX}, "writes":{"x":null}}
            ],
            "final": {"x":null, "y":0, "z":3}
        });
        assert_eq!(
            audit(history.clone()),
            json!({"serializable":true,"order":["delete","insert"]})
        );
        history["final"]["z"] = json!(4);
        assert_eq!(audit(history), json!({"serializable":false,"order":null}));
    }

    #[test]
    fn transaction_count_is_bounded() {
        for count in [0, 8, 9] {
            let transactions: Vec<_> = (0..count)
                .map(|i| json!({"id":i.to_string(), "reads":{"x":0}, "writes":{}}))
                .collect();
            let history: SerialHistory = serde_json::from_value(json!({
                "initial":{"x":0}, "transactions":transactions, "final":{"x":0}
            }))
            .unwrap();
            match count {
                8 => assert_eq!(history.audit().unwrap().order.unwrap().len(), 8),
                _ => assert!(history.audit().is_err()),
            }
        }
    }

    #[test]
    fn rejects_malformed_objects_before_searching() {
        const VALID: &str = r#"{"initial":{"x":null},"transactions":[{"id":"a","reads":{"x":null},"writes":{"x":1}}],"final":{"x":1}}"#;
        assert!(
            serde_json::from_str::<SerialHistory>(VALID)
                .unwrap()
                .audit()
                .unwrap()
                .serializable
        );
        for invalid in [
            VALID.replace(r#""id":"a""#, r#""id":" ""#),
            VALID.replace(r#""x""#, r#""  ""#),
            VALID.replace(r#""x":null"#, r#""x":null,"x":0"#),
            VALID.replace(r#""writes":{"x":1}"#, r#""writes":{"x":1,"x":2}"#),
            VALID.replace(r#""reads":{"x""#, r#""reads":{"z""#),
            VALID.replace(r#""writes":{"x""#, r#""writes":{"z""#),
            VALID.replace(r#""final":{"x":1}"#, r#""final":{}"#),
            VALID.replace(r#""initial":{"x":null}"#, r#""initial":{}"#),
            VALID.replace(r#""id":"a""#, r#""id":"a","id":"b""#),
            VALID.replace(r#""reads":{"x":null},"#, ""),
            VALID.replace(r#""final""#, r#""extra":0,"final""#),
            VALID.replace(r#""id""#, r#""status":"aborted","id""#),
            VALID.replace(r#","final":{"x":1}"#, ""),
            VALID.replace(":1", ":-1"),
            VALID.replace(":1", ":1.5"),
            VALID.replace(":1", ":18446744073709551616"),
            r#"{"initial":{},"transactions":[{"id":"a","reads":{},"writes":{}},{"id":"a","reads":{},"writes":{}}],"final":{}}"#.into(),
            r#"{"initial":{},"transactions":[["a",{},{}]],"final":{}}"#.into(),
            r#"[{},[{"id":"a","reads":{},"writes":{}}],{}]"#.into(),
        ] {
            if let Ok(history) = serde_json::from_str::<SerialHistory>(&invalid) {
                assert!(history.audit().is_err(), "accepted {invalid}");
            }
        }
    }
}
