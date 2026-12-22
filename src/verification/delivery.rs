//! Compare two runners when notifications can arrive after a verdict.
//!
//! Record the same external event sequence through completion in all four
//! runs. Snapshot `seen` when the check runs and keep recording
//! `published` until the end of the scheduled turn. A failed runner must
//! identify the first violation it saw by its zero-based publication index.
//!
//! Deserialize a [`DeliveryReplay`] with `before` and `after` pairs. Each
//! `baseline` and `candidate` row records the same seed, input, clock,
//! predicate, budget, and ordered events. Run path `"0"` once for one turn
//! without shrinking. Record one call, one check, and as many executions as
//! the positive operation budget. Each notification has a `checkpoint` name,
//! JSON `value`, and boolean `ok`. Use `index: null` if the check did not report a violation.
//!
//! If both runners wait for a common barrier, set `joined` to the expected
//! checkpoint names in order, including repeats. All four checks must then
//! see every publication. Omit `joined` to allow a check to return early.
//!
//! The driver supplies event labels, checkpoint values, and predicate results.
//! The audit checks their consistency. It cannot verify the driver's clock,
//! when it took the snapshot, or the predicate implementation.

use super::paired::{Detection, ReplayStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Budget {
    runs: usize,
    turns: usize,
    operations: usize,
    path: String,
    shrink: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Publication {
    checkpoint: String,
    value: Value,
    ok: bool,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Event {
    Start(usize),
    Settled(usize),
    End,
}

fn validate_events(events: &[Event], operations: usize) -> Result<(), &'static str> {
    let Some((Event::End, steps)) = events.split_last() else {
        return Err("Missing end of turn");
    };
    if operations.checked_mul(2) != Some(steps.len()) {
        return Err("Expected one start and settlement per operation");
    }
    enum State {
        Waiting,
        Active,
        Done,
    }
    let mut jobs: Vec<_> = (0..operations).map(|_| State::Waiting).collect();
    for event in steps {
        match *event {
            Event::Start(i) if matches!(jobs.get(i), Some(State::Waiting)) => {
                jobs[i] = State::Active
            }
            Event::Settled(i) if matches!(jobs.get(i), Some(State::Active)) => {
                jobs[i] = State::Done
            }
            _ => return Err("Invalid job lifecycle"),
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    seed: i64,
    input: Value,
    clock: String,
    predicate: String,
    budget: Budget,
    calls: usize,
    checks: usize,
    executions: usize,
    events: Vec<Event>,
    published: Vec<Publication>,
    seen: Vec<Publication>,
    status: ReplayStatus,
    #[serde(deserialize_with = "Option::deserialize")]
    index: Option<usize>,
}

/// The two runners execute the same release.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pair<T> {
    pub baseline: T,
    pub candidate: T,
}

/// A replay on the affected release and a control on the repaired release.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryReplay {
    #[serde(default, deserialize_with = "deserialize_joined")]
    joined: Option<Vec<String>>,
    before: Pair<Row>,
    after: Pair<Row>,
}

fn deserialize_joined<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let names = Vec::<String>::deserialize(d)?;
    if names.is_empty() || names.iter().any(|name| name.trim().is_empty()) {
        return Err(serde::de::Error::custom("Expected named checkpoints"));
    }
    Ok(Some(names))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The runner failed at the first visible violation.
    Detected,
    /// The first violation arrived after the runner returned.
    Late,
    /// The runner passed despite a visible violation.
    Missed,
    /// All publications satisfied the predicate.
    Clean,
}

/// Only a matching failure counts as detection on the affected release.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DeliveryReport {
    pub detection: Detection,
    pub before: Pair<Outcome>,
    pub after: Pair<Outcome>,
}

impl Row {
    fn audit(&self, reference: &Row, first: Option<usize>) -> Result<Outcome, &'static str> {
        if self.seed != reference.seed || self.input != reference.input {
            return Err("Different input or seed");
        }
        if self.clock != reference.clock || self.predicate != reference.predicate {
            return Err("Different clock or predicate");
        }
        if self.budget != reference.budget || self.events != reference.events {
            return Err("Different replay budget or event sequence");
        }
        if self.calls != 1 || self.checks != 1 || self.executions != self.budget.operations {
            return Err("Incomplete or repeated execution");
        }
        if !self.published.starts_with(&self.seen) {
            return Err("Expected a prefix of the published notifications");
        }
        let visible = first.filter(|&index| index < self.seen.len());
        match (self.status, self.index, visible) {
            (ReplayStatus::Failed, Some(index), Some(i)) if i == index => Ok(Outcome::Detected),
            (ReplayStatus::Passed, index, Some(i)) if index.is_none_or(|n| n == i) => {
                Ok(Outcome::Missed)
            }
            (ReplayStatus::Passed, None, None) if first.is_some() => Ok(Outcome::Late),
            (ReplayStatus::Passed, None, None) => Ok(Outcome::Clean),
            _ => Err("Verdict lacks matching evidence"),
        }
    }
}

impl Pair<Row> {
    fn audit(
        &self,
        reference: &Row,
        joined: Option<&[String]>,
    ) -> Result<Pair<Outcome>, &'static str> {
        let publications = &self.baseline.published;
        if publications.is_empty() || publications.iter().any(|p| p.checkpoint.trim().is_empty()) {
            return Err("Expected named publications");
        }
        if publications != &self.candidate.published {
            return Err("Different publications on the same release");
        }
        if let Some(expected) = joined {
            if publications.iter().map(|p| &p.checkpoint).ne(expected) {
                return Err("Unexpected checkpoint sequence at the barrier");
            }
            if self.baseline.seen != *publications || self.candidate.seen != *publications {
                return Err("Incomplete observations at the barrier");
            }
        }
        let first = publications.iter().position(|p| !p.ok);
        Ok(Pair {
            baseline: self.baseline.audit(reference, first)?,
            candidate: self.candidate.audit(reference, first)?,
        })
    }
}

impl DeliveryReplay {
    /// Reject drift across runs and any violation on the repaired release,
    /// including notifications that neither runner saw before returning.
    pub fn audit(&self) -> Result<DeliveryReport, &'static str> {
        let reference = &self.before.baseline;
        let budget = &reference.budget;
        if budget.runs != 1
            || budget.turns != 1
            || budget.operations == 0
            || budget.path != "0"
            || budget.shrink
        {
            return Err("Expected one fixed nonempty turn without shrinking");
        }
        if reference.clock.trim().is_empty() || reference.predicate.trim().is_empty() {
            return Err("Missing clock or predicate");
        }
        validate_events(&reference.events, budget.operations)?;
        let before = self.before.audit(reference, self.joined.as_deref())?;
        let after = self.after.audit(reference, self.joined.as_deref())?;
        use Outcome::*;
        if after.baseline != Clean {
            return Err("Repaired release published a violation");
        }
        let detection = match (&before.baseline, &before.candidate) {
            (Clean, Clean) => Detection::NotTriggered,
            (Detected, Detected) => Detection::Both,
            (Detected, _) => Detection::BaselineOnly,
            (_, Detected) => Detection::CandidateOnly,
            _ => Detection::Neither,
        };
        Ok(DeliveryReport {
            detection,
            before,
            after,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn replay() -> Value {
        let initial = json!({"checkpoint":"start", "value":null, "ok":true});
        let done = json!({"checkpoint":"finish", "value":1, "ok":true});
        let control = json!({
            "seed":42, "input":{"count":1}, "clock":"virtual", "predicate":"count",
            "budget":{"runs":1, "turns":1, "operations":2, "path":"0", "shrink":false},
            "calls":1, "checks":1, "executions":2, "events":[{"start":0},{"start":1},{"settled":1},{"settled":0},"end"],
            "published":[initial,done], "seen":[initial], "status":"passed", "index":null
        });
        let mut late = control.clone();
        late["published"][1] = json!({"checkpoint":"finish", "value":2, "ok":false});
        let mut hit = late.clone();
        hit["seen"] = hit["published"].clone();
        hit["status"] = json!("failed");
        hit["index"] = json!(1);
        json!({
            "before":{"baseline":late, "candidate":hit},
            "after":{"baseline":control, "candidate":control}
        })
    }

    fn audit(input: Value) -> Result<Value, &'static str> {
        let replay: DeliveryReplay = serde_json::from_value(input).map_err(|_| "Invalid replay")?;
        Ok(serde_json::to_value(replay.audit()?).unwrap())
    }

    fn joined_replay() -> Value {
        let mut input = replay();
        input["joined"] = json!(["start", "finish"]);
        for release in ["before", "after"] {
            for engine in ["baseline", "candidate"] {
                let row = &mut input[release][engine];
                row["seen"] = row["published"].clone();
            }
        }
        input
    }

    #[test]
    fn joined_requires_a_visible_miss_for_a_candidate_only_detection() {
        let mut input = joined_replay();
        assert_eq!(
            audit(input.clone()).unwrap(),
            json!({
                "detection":"candidateOnly",
                "before":{"baseline":"missed", "candidate":"detected"},
                "after":{"baseline":"clean", "candidate":"clean"}
            })
        );
        input["before"]["baseline"]["seen"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(audit(input.clone()).is_err());
        input.as_object_mut().unwrap().remove("joined");
        assert_eq!(audit(input).unwrap()["before"]["baseline"], "late");
    }

    #[test]
    fn joined_rejects_partial_observations_on_the_repair() {
        for engine in ["baseline", "candidate"] {
            let mut input = joined_replay();
            input["after"][engine]["seen"].as_array_mut().unwrap().pop();
            assert!(audit(input).is_err());
        }
    }

    #[test]
    fn joined_rejects_dropped_or_reordered_checkpoints_even_when_runners_agree() {
        for release in ["before", "after"] {
            for drop_last in [true, false] {
                let mut input = joined_replay();
                input["before"] = input["after"].clone();
                for engine in ["baseline", "candidate"] {
                    let row = &mut input[release][engine];
                    let events = row["published"].as_array_mut().unwrap();
                    if drop_last {
                        events.pop();
                    } else {
                        events.reverse();
                    }
                    row["seen"] = row["published"].clone();
                }
                assert!(audit(input).is_err());
            }
        }
    }

    #[test]
    fn joined_requires_nonempty_names_and_preserves_repeats() {
        for joined in [Value::Null, json!([]), json!(["start", " "])] {
            let mut input = joined_replay();
            input["joined"] = joined;
            assert!(audit(input).is_err());
        }
        let mut input = joined_replay();
        input["joined"] = json!(["start", "start"]);
        for release in ["before", "after"] {
            for engine in ["baseline", "candidate"] {
                for field in ["published", "seen"] {
                    input[release][engine][field][1]["checkpoint"] = json!("start");
                }
            }
        }
        assert_eq!(audit(input).unwrap()["detection"], "candidateOnly");
    }

    #[test]
    fn distinguishes_late_delivery_from_a_visible_miss() {
        let mut input = replay();
        assert_eq!(
            audit(input.clone()).unwrap(),
            json!({
                "detection":"candidateOnly",
                "before":{"baseline":"late", "candidate":"detected"},
                "after":{"baseline":"clean", "candidate":"clean"}
            })
        );
        let candidate = &mut input["before"]["candidate"];
        candidate["status"] = json!("passed");
        candidate["index"] = Value::Null;
        let result = audit(input).unwrap();
        assert_eq!(result["detection"], "neither");
        assert_eq!(
            result["before"],
            json!({"baseline":"late","candidate":"missed"})
        );
    }

    #[test]
    fn rejects_bad_job_sequences_even_if_all_four_agree() {
        for event in [
            json!({"start":1}),
            json!({"settled":0}),
            json!({"start":2}),
            json!("end"),
        ] {
            let mut input = replay();
            for release in ["before", "after"] {
                for engine in ["baseline", "candidate"] {
                    input[release][engine]["events"][0] = event.clone();
                }
            }
            assert!(audit(input).is_err());
        }
    }

    #[test]
    fn distinguishes_a_swallowed_violation_from_a_late_publication() {
        let mut input = replay();
        input["before"]["candidate"]["status"] = json!("passed");
        let result = audit(input).unwrap();
        assert_eq!(
            result["before"],
            json!({"baseline":"late", "candidate":"missed"})
        );
    }

    #[test]
    fn scores_each_runner_symmetrically_and_requires_a_trigger() {
        let mut input = replay();
        let before = &mut input["before"];
        let late = before["baseline"].clone();
        before["baseline"] = before["candidate"].clone();
        assert_eq!(audit(input.clone()).unwrap()["detection"], "both");
        input["before"]["candidate"] = late;
        assert_eq!(audit(input.clone()).unwrap()["detection"], "baselineOnly");
        input["before"] = input["after"].clone();
        assert_eq!(audit(input).unwrap()["detection"], "notTriggered");
    }

    #[test]
    fn rejects_drift_in_work_events_publications_and_verdicts() {
        for (field, value) in [
            ("/seed", json!(41)),
            ("/input/count", json!(2)),
            ("/clock", json!("wall")),
            ("/predicate", json!("positive")),
            ("/budget/operations", json!(1)),
            ("/calls", json!(2)),
            ("/checks", json!(0)),
            ("/executions", json!(1)),
            (
                "/events",
                json!([{"start":0},{"start":1},{"settled":0},{"settled":1},"end"]),
            ),
            ("/events", json!([{"start":0},"end"])),
            ("/published/1/value", json!(0)),
            ("/seen/0/checkpoint", json!("finish")),
            ("/seen/0/value", json!(0)),
            ("/seen/0/ok", json!(false)),
            ("/index", json!(0)),
        ] {
            let mut input = replay();
            *input["after"]["candidate"].pointer_mut(field).unwrap() = value;
            assert!(audit(input).is_err(), "{field}");
        }
        let mut input = replay();
        input["before"]["baseline"]
            .as_object_mut()
            .unwrap()
            .remove("index");
        assert!(audit(input).is_err());
    }

    #[test]
    fn allows_an_empty_snapshot_but_requires_publications() {
        let mut input = replay();
        for engine in ["baseline", "candidate"] {
            input["after"][engine]["seen"] = json!([]);
        }
        assert_eq!(audit(input.clone()).unwrap()["after"]["baseline"], "clean");
        for engine in ["baseline", "candidate"] {
            input["after"][engine]["published"] = json!([]);
        }
        assert!(audit(input).is_err());
    }

    #[test]
    fn failures_must_point_to_the_first_visible_violation() {
        let mut input = replay();
        input["before"]["candidate"]["seen"] = input["before"]["baseline"]["seen"].clone();
        assert!(audit(input).is_err());
        let mut input = replay();
        for engine in ["baseline", "candidate"] {
            let row = &mut input["before"][engine];
            row["published"][0]["ok"] = json!(false);
            row["seen"][0]["ok"] = json!(false);
        }
        assert!(audit(input).is_err());
    }

    #[test]
    fn rejects_invalid_shared_controls_and_late_failures_on_the_repair() {
        for (field, value) in [
            ("/clock", json!("")),
            ("/predicate", json!(" ")),
            ("/budget/runs", json!(2)),
            ("/budget/turns", json!(0)),
            ("/budget/path", json!("1")),
            ("/budget/shrink", json!(true)),
            ("/events", json!([])),
            ("/published/1/ok", json!(false)),
        ] {
            let mut input = replay();
            for release in ["before", "after"] {
                for engine in ["baseline", "candidate"] {
                    *input[release][engine].pointer_mut(field).unwrap() = value.clone();
                }
            }
            assert!(audit(input).is_err(), "{field}");
        }
    }
}
