//! Audit effects and notifications by their originating history.

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    Start(usize),
    Cancel(usize),
    End(usize),
    Effect(usize),
    Notify(Notification),
}

// An untagged struct variant requires named fields and rejects positional arrays.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Notification {
    Route { source: usize, target: usize },
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    AfterCancel,
    CrossHistory,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Violation {
    pub index: usize,
    pub kind: Kind,
}

/// Histories run one at a time with consecutive IDs from zero. Effects and
/// notifications may arrive after their owner ends. Return every violation
/// in event order, indexed from zero, or reject the whole malformed trace.
pub fn audit(events: &[Event]) -> Result<Vec<Violation>, &'static str> {
    let mut cancelled = Vec::new();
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
            Event::Effect(id) => {
                if *cancelled.get(id).ok_or("Unknown effect owner")? {
                    violations.push(Violation {
                        index,
                        kind: Kind::AfterCancel,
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
            json!({"effect":1}),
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
