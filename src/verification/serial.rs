//! Check if a serial execution explains the recorded reads and final state.
//!
//! Record one to eight committed transactions. Each transaction reads from
//! the state before any of its writes and applies all writes atomically.
//! Omit aborted attempts. Input order imposes no real-time constraints.
//! Supply intervals for every transaction to enforce real-time precedence.
//! The check covers only listed keys and observations, including ordered
//! range scans. It cannot check intermediate writes.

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
        #[serde(default, deserialize_with = "non_null_interval")]
        interval: Option<Interval>,
        #[serde(default)]
        ranges: Vec<RangeRead>,
    },
}

/// Invocation and completion ticks on a common monotonic timeline.
/// A transaction must precede another if its end is strictly before the
/// other's start. Equal ticks allow either order.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Interval {
    Closed { start: u64, end: u64 },
}

fn non_null_interval<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Interval>, D::Error> {
    Interval::deserialize(d).map(Some)
}

/// Complete scan of present rows in UTF-8 key order over `[start, end)`.
/// Equal or inverted bounds denote an empty result. Duplicate or
/// out-of-order rows are evidence against serializability.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum RangeRead {
    Scan {
        start: String,
        end: String,
        rows: Vec<(String, u64)>,
    },
}

impl RangeRead {
    fn matches(&self, state: &Values) -> bool {
        let Self::Scan { start, end, rows } = self;
        if start >= end {
            return rows.is_empty();
        }
        state
            .range::<String, _>(start..end)
            .filter_map(|(key, value)| value.map(|v| (key, v)))
            .eq(rows.iter().map(|(key, value)| (key, *value)))
    }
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
        let Transaction::Commit {
            interval: first, ..
        } = &transactions[0];
        for Transaction::Commit {
            id,
            reads,
            writes,
            interval,
            ranges,
        } in transactions
        {
            if interval.is_some() != first.is_some() {
                return Err("Expected intervals for all transactions or none");
            }
            if let Some(Interval::Closed { start, end }) = interval
                && start > end
            {
                return Err("Transaction starts after it ends");
            }
            for RangeRead::Scan { start, end, .. } in ranges {
                if start.trim().is_empty() || end.trim().is_empty() {
                    return Err("Expected nonblank range bounds");
                }
            }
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
    let earliest_end = transactions
        .iter()
        .filter_map(|Transaction::Commit { id, interval, .. }| {
            let Interval::Closed { end, .. } = interval.as_ref()?;
            (!order.contains(&id.as_str())).then_some(*end)
        })
        .min();
    for Transaction::Commit {
        id,
        reads,
        writes,
        interval,
        ranges,
    } in transactions
    {
        if let (Some(end), Some(Interval::Closed { start, .. })) = (earliest_end, interval)
            && end < *start
        {
            continue;
        }
        if order.contains(&id.as_str())
            || reads.iter().any(|(key, value)| state[key] != *value)
            || ranges.iter().any(|scan| !scan.matches(state))
        {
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
    fn missing_insert_requires_the_scan_to_overlap_or_precede_the_writer() {
        let mut history = json!({
            "initial":{"b":null},
            "transactions":[
                {"id":"insert","interval":{"start":1,"end":3},"reads":{},"writes":{"b":1}},
                {"id":"scan","interval":{"start":4,"end":4},"reads":{},"writes":{},
                 "ranges":[{"start":"a","end":"c","rows":[]}]}
            ],
            "final":{"b":1}
        });
        assert_eq!(
            audit(history.clone()),
            json!({"serializable":false,"order":null})
        );
        for start in [3, 2] {
            history["transactions"][1]["interval"]["start"] = json!(start);
            assert_eq!(
                audit(history.clone()),
                json!({"serializable":true,"order":["scan","insert"]})
            );
        }
    }

    #[test]
    fn scans_share_the_pre_write_snapshot_and_skip_deleted_keys() {
        let mut history = json!({
            "initial":{"a":1,"b":2,"c":3},
            "transactions":[
                {"id":"observe","interval":{"start":2,"end":3},"reads":{},"writes":{},
                 "ranges":[{"start":"a","end":"c","rows":[["a",1]]}]},
                {"id":"delete","interval":{"start":0,"end":1},"reads":{"b":2},"writes":{"b":null},
                 "ranges":[{"start":"a","end":"c","rows":[["a",1],["b",2]]},
                           {"start":"c","end":"a","rows":[]},
                           {"start":"a","end":"a","rows":[]}]}
            ],
            "final":{"a":1,"b":null,"c":3}
        });
        assert_eq!(
            audit(history.clone()),
            json!({"serializable":true,"order":["delete","observe"]})
        );
        history["transactions"][1]["ranges"][1]["rows"] = json!([["b", 2]]);
        assert_eq!(audit(history), json!({"serializable":false,"order":null}));
    }

    #[test]
    fn incorrect_scan_results_are_evidence() {
        let mut history = json!({
            "initial":{"a":1,"b":2,"d":4},
            "transactions":[{"id":"scan","reads":{},"writes":{},
                "ranges":[{"start":"a","end":"d","rows":[["a",1],["b",2]]}]}],
            "final":{"a":1,"b":2,"d":4}
        });
        assert_eq!(audit(history.clone())["serializable"], true);
        for rows in [
            json!([["a", 1], ["b", 2], ["d", 4]]),
            json!([["a", 1], ["b", 2], ["c", 3]]),
            json!([["a", 1], ["a", 1], ["b", 2]]),
            json!([["b", 2], ["a", 1]]),
            json!([["a", 1], ["b", 3]]),
        ] {
            history["transactions"][0]["ranges"][0]["rows"] = rows;
            assert_eq!(
                audit(history.clone()),
                json!({"serializable":false,"order":null})
            );
        }
    }

    #[test]
    fn rejects_invalid_intervals_and_scan_shapes() {
        for extra in [
            json!({"interval":null}),
            json!({"interval":[0,1]}),
            json!({"interval":{"start":1,"end":0}}),
            json!({"interval":{"start":0,"end":1,"extra":0}}),
            json!({"ranges":null}),
            json!({"ranges":[["a","b",[]]]}),
            json!({"ranges":[{"start":" ","end":"b","rows":[]}]}),
            json!({"ranges":[{"start":"a","end":"","rows":[]}]}),
            json!({"ranges":[{"start":"a","end":"b","rows":[],"extra":0}]}),
            json!({"ranges":[{"start":"a","end":"b","rows":[["a",null]]}]}),
        ] {
            let mut tx = json!({"id":"scan","reads":{},"writes":{}});
            tx.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let input = json!({"initial":{},"transactions":[tx],"final":{}});
            if let Ok(history) = serde_json::from_value::<SerialHistory>(input) {
                assert!(history.audit().is_err(), "accepted {extra}");
            }
        }
        let mixed: SerialHistory = serde_json::from_value(json!({
            "initial":{},"transactions":[
                {"id":"a","reads":{},"writes":{}},
                {"id":"b","reads":{},"writes":{},"interval":{"start":0,"end":1}}
            ],"final":{}
        }))
        .unwrap();
        assert!(mixed.audit().is_err());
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
