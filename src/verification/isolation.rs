//! Audit effects, committed writes and notifications by their originating history.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    Start(usize),
    Cancel(usize),
    End(usize),
    Effect(usize),
    #[serde(alias = "invalidate")]
    Write(Write),
    Commit(Commit),
    Notify(Notification),
}

// Untagged struct variants require named fields and reject positional arrays.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Write {
    Commit { owner: usize, key: String },
}

/// An epoch and revision. Decimal strings preserve u64 values in JS clients.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct Version(
    #[serde(deserialize_with = "counter")] pub u64,
    #[serde(deserialize_with = "counter")] pub u64,
);

fn counter<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Counter {
        Number(u64),
        Decimal(String),
    }
    match Counter::deserialize(d)? {
        Counter::Number(n) => Ok(n),
        Counter::Decimal(s) if s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map_err(serde::de::Error::custom)
        }
        _ => Err(serde::de::Error::custom(
            "Expected an unsigned decimal counter",
        )),
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Commit {
    Versioned {
        owner: usize,
        key: String,
        #[serde(deserialize_with = "Option::deserialize")]
        base: Option<Version>,
        version: Version,
        deleted: bool,
        #[serde(default)]
        reads: Vec<(String, Option<Version>)>,
    },
}

enum LastWrite {
    Owner(usize),
    Live(Version),
    Tombstone(Version),
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Notification {
    Route { source: usize, target: usize },
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    AfterCancel,
    StaleWrite,
    StaleRead,
    CrossHistory,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Violation {
    pub index: usize,
    pub kind: Kind,
}

/// Histories run one at a time with consecutive IDs from zero. Effects, writes
/// and notifications may arrive after their owner ends. For each key use
/// either `write` and `invalidate` (highest owner wins) or `commit`.
///
/// A commit must name the last committed `[epoch, revision]` as its base,
/// including after a stale write. Only the initial insert has a null base.
/// Updates and deletions advance the revision within an epoch. Recreating
/// a deleted key starts a higher epoch and may reset the revision.
/// For derived writes, `reads` lists [key, version] pairs from the
/// successful attempt. A null version means the key never existed.
/// Only use this check for dependencies that must remain current at commit.
/// Return every violation in event order, indexed from zero, or reject the
/// whole malformed trace.
pub fn audit(events: &[Event]) -> Result<Vec<Violation>, &'static str> {
    let mut cancelled = Vec::new();
    let mut latest = HashMap::new();
    let mut active = None;
    let mut violations = Vec::new();
    for (index, event) in events.iter().enumerate() {
        match *event {
            Event::Start(id) if active.is_none() && id == cancelled.len() => {
                active = Some(id);
                cancelled.push(false);
            }
            Event::Cancel(id) if active == Some(id) && !cancelled[id] => cancelled[id] = true,
            Event::End(id) if active == Some(id) => active = None,
            Event::Effect(id)
            | Event::Write(Write::Commit { owner: id, .. })
            | Event::Commit(Commit::Versioned { owner: id, .. }) => {
                if *cancelled.get(id).ok_or("Unknown effect owner")? {
                    violations.push(Violation {
                        index,
                        kind: Kind::AfterCancel,
                    });
                }
                let (key, next, base) = match *event {
                    Event::Write(Write::Commit { ref key, .. }) => {
                        (key, LastWrite::Owner(id), None)
                    }
                    Event::Commit(Commit::Versioned {
                        ref key,
                        base,
                        version,
                        deleted,
                        ref reads,
                        ..
                    }) => {
                        if !reads_are_current(&latest, reads)? {
                            violations.push(Violation {
                                index,
                                kind: Kind::StaleRead,
                            });
                        }
                        let next = if deleted {
                            LastWrite::Tombstone(version)
                        } else {
                            LastWrite::Live(version)
                        };
                        (key, next, base)
                    }
                    _ => continue,
                };
                if key.trim().is_empty() {
                    return Err("Expected a nonblank write key");
                }
                if !record(&mut latest, key, next, base)? {
                    violations.push(Violation {
                        index,
                        kind: Kind::StaleWrite,
                    });
                }
            }
            Event::Notify(Notification::Route { source, target }) => {
                if source >= cancelled.len() || target >= cancelled.len() {
                    return Err("Unknown notification source or target");
                }
                if source != target {
                    violations.push(Violation {
                        index,
                        kind: Kind::CrossHistory,
                    });
                }
            }
            _ => return Err("Invalid history lifecycle"),
        }
    }
    if cancelled.is_empty() || active.is_some() {
        return Err("Expected a nonempty trace of complete histories");
    }
    Ok(violations)
}

fn reads_are_current(
    latest: &HashMap<&str, LastWrite>,
    reads: &[(String, Option<Version>)],
) -> Result<bool, &'static str> {
    let mut keys = HashSet::new();
    let mut current = true;
    for (key, observed) in reads {
        if key.trim().is_empty() || !keys.insert(key) {
            return Err("Expected distinct nonblank read keys");
        }
        let version = match latest.get(key.as_str()) {
            None => None,
            Some(LastWrite::Live(v) | LastWrite::Tombstone(v)) => Some(*v),
            Some(LastWrite::Owner(_)) => return Err("Expected versioned read dependency"),
        };
        current &= *observed == version;
    }
    Ok(current)
}

fn record<'a>(
    latest: &mut HashMap<&'a str, LastWrite>,
    key: &'a str,
    next: LastWrite,
    base: Option<Version>,
) -> Result<bool, &'static str> {
    use LastWrite::*;
    let valid = match (latest.get(key), &next) {
        (None, Owner(_)) => true,
        (Some(Owner(previous)), Owner(owner)) if owner < previous => return Ok(false),
        (Some(Owner(_)), Owner(_)) => true,
        (None, Live(_)) => base.is_none(),
        (None, Tombstone(_)) | (Some(Tombstone(_)), Tombstone(_)) => false,
        (
            Some(Live(previous)),
            Live(Version(epoch, revision)) | Tombstone(Version(epoch, revision)),
        ) => base == Some(*previous) && *epoch == previous.0 && *revision > previous.1,
        (Some(Tombstone(previous)), Live(Version(epoch, _))) => {
            base == Some(*previous) && *epoch > previous.0
        }
        _ => return Err("Cannot mix write or invalidate with commit for one key"),
    };
    latest.insert(key, next);
    Ok(valid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn replay(input: Value) -> Result<Value, &'static str> {
        let events: Vec<Event> = serde_json::from_value(input).map_err(|_| "Invalid event")?;
        Ok(serde_json::to_value(audit(&events)?).unwrap())
    }

    #[test]
    fn a_late_notification_is_safe_only_for_its_owner() {
        let mut events = json!([
            {"start":0}, {"effect":0}, {"cancel":0}, {"end":0},
            {"start":1}, {"effect":1}, {"notify":{"source":0,"target":0}},
            {"notify":{"source":1,"target":1}}, {"end":1}
        ]);
        assert_eq!(replay(events.clone()).unwrap(), json!([]));
        events[6]["notify"]["target"] = json!(1);
        assert_eq!(
            replay(events).unwrap(),
            json!([{"index":6,"kind":"crossHistory"}])
        );
    }

    #[test]
    fn cancellation_survives_end_and_the_next_start() {
        let events = json!([
            {"start":0}, {"cancel":0}, {"effect":0}, {"end":0},
            {"start":1}, {"notify":{"source":1,"target":0}}, {"effect":0},
            {"effect":1}, {"end":1}
        ]);
        assert_eq!(
            replay(events).unwrap(),
            json!([
                {"index":2,"kind":"afterCancel"},
                {"index":5,"kind":"crossHistory"},
                {"index":6,"kind":"afterCancel"}
            ])
        );
    }

    #[test]
    fn invalidation_prevents_a_late_fill_even_when_the_key_is_absent() {
        let events = json!([
            {"start":0},{"end":0},{"start":1},{"end":1},{"start":2},
            {"invalidate":{"owner":2,"key":"item"}},
            {"write":{"owner":0,"key":"item"}},{"end":2}
        ]);
        assert_eq!(
            replay(events).unwrap(),
            json!([{"index":6,"kind":"staleWrite"}])
        );
    }

    #[test]
    fn checks_all_completion_orders_for_three_writers() {
        for ([a, b, c], stale_indices) in [
            ([0, 1, 2], vec![]),
            ([0, 2, 1], vec![8]),
            ([1, 0, 2], vec![7]),
            ([1, 2, 0], vec![8]),
            ([2, 0, 1], vec![7, 8]),
            ([2, 1, 0], vec![7, 8]),
        ] {
            let events = json!([
                {"start":0}, {"end":0}, {"start":1}, {"end":1}, {"start":2}, {"end":2},
                {"write":{"owner":a,"key":"item"}},
                {"write":{"owner":b,"key":"item"}},
                {"write":{"owner":c,"key":"item"}}
            ]);
            let expected: Vec<_> = stale_indices
                .into_iter()
                .map(|index| json!({"index":index,"kind":"staleWrite"}))
                .collect();
            assert_eq!(replay(events).unwrap(), json!(expected), "{a}, {b}, {c}");
        }
    }

    #[test]
    fn a_repair_does_not_hide_an_intervening_stale_write() {
        let events = json!([
            {"start":0}, {"end":0}, {"start":1},
            {"write":{"owner":1,"key":"item"}},
            {"write":{"owner":0,"key":"item"}},
            {"write":{"owner":1,"key":"item"}},
            {"write":{"owner":0,"key":"other"}},
            {"write":{"owner":1,"key":"item"}},
            {"effect":0}, {"end":1}
        ]);
        assert_eq!(
            replay(events).unwrap(),
            json!([{"index":4,"kind":"staleWrite"}])
        );
    }

    #[test]
    fn cancelled_writes_still_commit_and_report_cancellation_first() {
        let events = json!([
            {"start":0}, {"cancel":0}, {"end":0}, {"start":1}, {"cancel":1}, {"end":1},
            {"write":{"owner":1,"key":"item"}},
            {"write":{"owner":0,"key":"item"}}
        ]);
        assert_eq!(
            replay(events).unwrap(),
            json!([
                {"index":6,"kind":"afterCancel"},
                {"index":7,"kind":"afterCancel"},
                {"index":7,"kind":"staleWrite"}
            ])
        );
    }

    #[test]
    fn retry_uses_the_latest_snapshot_even_if_the_owner_started_earlier() {
        let events = json!([
            {"start":0}, {"end":0}, {"start":1},
            {"commit":{"owner":1,"key":"item","base":null,"version":[1,1],"deleted":false}},
            {"commit":{"owner":1,"key":"item","base":[1,1],"version":[1,4],"deleted":true}},
            {"commit":{"owner":0,"key":"item","base":[1,4],"version":[2,1],"deleted":false}},
            {"commit":{"owner":1,"key":"item","base":[2,1],"version":[2,2],"deleted":false}},
            {"commit":{"owner":0,"key":"item","base":[2,2],"version":[2,3],"deleted":false}},
            {"write":{"owner":1,"key":"other"}}, {"end":1}
        ]);
        assert_eq!(replay(events.clone()).unwrap(), json!([]));
        for (index, base) in [(4, [1, 0]), (5, [1, 1]), (6, [1, 1])] {
            let mut stale = events.clone();
            stale[index]["commit"]["base"] = json!(base);
            assert_eq!(
                replay(stale).unwrap(),
                json!([{"index":index,"kind":"staleWrite"}])
            );
        }
    }

    #[test]
    fn decimal_versions_preserve_adjacent_counters_past_js_precision() {
        let mut events = json!([
            {"start":0},
            {"commit":{"owner":0,"key":"a","base":null,"version":[1,"9007199254740992"],"deleted":false}},
            {"commit":{"owner":0,"key":"a","base":["1",9007199254740992u64],"version":[1,"9007199254740993"],"deleted":false}},
            {"end":0}
        ]);
        assert_eq!(replay(events.clone()).unwrap(), json!([]));
        for invalid in ["18446744073709551616", "-1", "+1", "1e2", ""] {
            events[2]["commit"]["version"][1] = json!(invalid);
            assert!(replay(events.clone()).is_err());
        }
    }

    #[test]
    fn derived_writes_check_the_successful_attempt_even_when_values_match() {
        let mut trace = json!([
            {"start":0},
            {"commit":{"owner":0,"key":"item","base":null,"version":[1,1],"deleted":false}},
            {"end":0},{"start":1},
            {"commit":{"owner":1,"key":"item","base":[1,1],"version":[1,2],"deleted":true}},
            {"commit":{"owner":1,"key":"item","base":[1,2],"version":[2,1],"deleted":false}},
            {"commit":{"owner":0,"key":"result","base":null,"version":[1,1],"deleted":false,
                       "reads":[["missing",null],["item",[2,1]]]}},
            {"end":1}
        ]);
        assert_eq!(replay(trace.clone()).unwrap(), json!([]));
        for stale in [json!([1, 1]), json!([1, 2]), Value::Null] {
            trace[6]["commit"]["reads"][1][1] = stale;
            assert_eq!(
                replay(trace.clone()).unwrap(),
                json!([{"index":6,"kind":"staleRead"}])
            );
        }
        for invalid in [
            json!([["item", null], ["item", null]]),
            json!([[" ", null]]),
            json!([["k"]]),
        ] {
            trace[6]["commit"]["reads"] = invalid;
            assert!(replay(trace.clone()).is_err());
        }
    }

    #[test]
    fn cancelled_commit_records_the_actual_version_even_if_stale() {
        let events = json!([
            {"start":0}, {"cancel":0}, {"end":0}, {"start":1},
            {"commit":{"owner":1,"key":"item","base":null,"version":[1,2],"deleted":false}},
            {"commit":{"owner":0,"key":"item","base":[1,2],"version":[1,1],"deleted":true}},
            {"commit":{"owner":1,"key":"item","base":[1,1],"version":[2,0],"deleted":false}},
            {"end":1}
        ]);
        assert_eq!(
            replay(events).unwrap(),
            json!([{"index":5,"kind":"afterCancel"},{"index":5,"kind":"staleWrite"}])
        );
    }

    #[test]
    fn flags_version_reuse_and_invalid_deletion_transitions_as_stale() {
        let events = json!([
            {"start":0},
            {"commit":{"owner":0,"key":"a","base":null,"version":[1,1],"deleted":true}},
            {"commit":{"owner":0,"key":"a","base":[1,1],"version":[1,2],"deleted":false}},
            {"commit":{"owner":0,"key":"a","base":[1,2],"version":[1,2],"deleted":false}},
            {"commit":{"owner":0,"key":"a","base":[1,2],"version":[2,3],"deleted":true}},
            {"commit":{"owner":0,"key":"a","base":[2,3],"version":[3,1],"deleted":true}},
            {"commit":{"owner":0,"key":"a","base":null,"version":[4,1],"deleted":false}},
            {"commit":{"owner":0,"key":"a","base":null,"version":[4,2],"deleted":false}},
            {"commit":{"owner":0,"key":"b","base":[1,1],"version":[1,2],"deleted":false}},
            {"end":0}
        ]);
        let expected: Vec<_> = (1..=8)
            .map(|index| json!({"index":index,"kind":"staleWrite"}))
            .collect();
        assert_eq!(replay(events).unwrap(), json!(expected));
    }

    #[test]
    fn rejects_mixed_versioning_for_one_key_in_either_order() {
        let commit =
            json!({"commit":{"owner":0,"key":"a","base":null,"version":[1,1],"deleted":false}});
        for implicit in [
            json!({"write":{"owner":0,"key":"a"}}),
            json!({"invalidate":{"owner":0,"key":"a"}}),
        ] {
            assert!(replay(json!([{"start":0},commit,implicit,{"end":0}])).is_err());
            assert!(replay(json!([{"start":0},implicit,commit,{"end":0}])).is_err());
        }
    }

    #[test]
    fn rejects_incomplete_overlapping_or_misnumbered_histories() {
        for events in [
            json!([]),
            json!([{"start":0}]),
            json!([{"start":1},{"end":1}]),
            json!([{"start":0},{"end":1}]),
            json!([{"start":0},{"end":0},{"start":0},{"end":0}]),
            json!([{"start":0},{"start":1},{"end":1},{"end":0}]),
            json!([{"start":0},{"cancel":0},{"cancel":0},{"end":0}]),
            json!([{"start":0},{"end":0},{"cancel":0}]),
            json!([{"start":0},{"cancel":0},{"effect":0}]),
        ] {
            assert!(replay(events.clone()).is_err(), "{events}");
        }
    }

    #[test]
    fn rejects_malformed_events_and_references_to_future_histories() {
        for event in [
            json!({"cancel":1}),
            json!({"commit":{"owner":0,"key":"a","version":[1,1],"deleted":false}}),
            json!({"commit":{"owner":1,"key":"a","base":null,"version":[1,1],"deleted":false}}),
            json!({"commit":{"owner":0,"key":" ","base":null,"version":[1,1],"deleted":false}}),
            json!({"commit":{"owner":0,"key":"a","base":null,"version":[1],"deleted":false}}),
            json!({"effect":1}),
            json!({"write":{"owner":1,"key":"item"}}),
            json!({"write":{"owner":0,"key":""}}),
            json!({"write":{"owner":0,"key":" \t"}}),
            json!({"write":{"owner":0,"key":42}}),
            json!({"write":{"owner":-1,"key":"item"}}),
            json!({"write":{"owner":0}}),
            json!({"write":{"key":"item"}}),
            json!({"write":{"owner":0,"key":"item","extra":0}}),
            json!({"write":[0,"item"]}),
            json!({"notify":{"source":1,"target":0}}),
            json!({"notify":{"source":0,"target":1}}),
            json!({"notify":{"source":0}}),
            json!({"notify":{"source":0,"target":0,"extra":0}}),
            json!({"notify":[0,0]}),
            json!({"effect":-1}),
            json!({"effect":0,"cancel":0}),
            json!({"other":0}),
        ] {
            let events = json!([{"start":0},event,{"end":0},{"start":1},{"end":1}]);
            assert!(replay(events).is_err(), "{event}");
        }
    }
}
