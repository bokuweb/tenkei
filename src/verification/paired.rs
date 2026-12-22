//! Audit a fixed replay against a known regression and its repaired release.
mod schedule;

pub use schedule::ReplaySchedule;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReplayBudget {
    pub runs: usize,
    pub operations: usize,
    pub path: String,
    pub shrink: bool,
}

fn deserialize_non_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The expected and observed arrays contain one JSON result per operation.
/// Clock and predicate identify shared implementations supplied by the caller.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayEvidence {
    pub seed: i64,
    pub input: Vec<Value>,
    pub clock: String,
    #[serde(default, deserialize_with = "deserialize_non_null")]
    pub schedule: Option<ReplaySchedule>,
    pub predicate: String,
    pub budget: ReplayBudget,
    pub calls: usize,
    pub checks: usize,
    pub executions: usize,
    pub actual: Vec<Value>,
    pub expected: Vec<Value>,
    pub status: ReplayStatus,
    /// First violation observed by the predicate, even if the runner passes.
    pub index: Option<usize>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReplayStatus {
    Passed,
    Failed,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayPair {
    pub baseline: ReplayEvidence,
    pub candidate: ReplayEvidence,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedRegression {
    pub before: ReplayPair,
    pub after: ReplayPair,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Detection {
    NotTriggered,
    Both,
    CandidateOnly,
    BaselineOnly,
    Neither,
}

impl PairedRegression {
    /// Fail closed on missing work, different observations or a failing control.
    /// A passing run can miss an observable mismatch. A failure must identify
    /// the first differing result to count as detection.
    pub fn classify(&self) -> Result<Detection, &'static str> {
        let reference = &self.before.baseline;
        let budget = &reference.budget;
        if reference.clock.trim().is_empty() || reference.predicate.trim().is_empty() {
            return Err("Missing clock or predicate");
        }
        if budget.runs != 1
            || budget.shrink
            || budget.operations == 0
            || budget.path.trim().is_empty()
        {
            return Err("Expected one fixed nonempty replay without shrinking");
        }
        for pair in [&self.before, &self.after] {
            for row in [&pair.baseline, &pair.candidate] {
                if row.input != reference.input || row.seed != reference.seed {
                    return Err("Different input or seed");
                }
                if row.clock != reference.clock {
                    return Err("Different clock");
                }
                if row.predicate != reference.predicate || row.expected != reference.expected {
                    return Err("Different predicate or expected results");
                }
                if row.budget != *budget {
                    return Err("Different replay budget");
                }
                if row.calls != 1
                    || row.checks != 1
                    || [
                        row.executions,
                        row.input.len(),
                        row.actual.len(),
                        row.expected.len(),
                    ]
                    .iter()
                    .any(|&n| n != budget.operations)
                {
                    return Err("Incomplete or repeated execution");
                }
                let first = row
                    .actual
                    .iter()
                    .zip(&row.expected)
                    .position(|(a, b)| a != b);
                match row.status {
                    ReplayStatus::Passed if row.index.is_none() || first == row.index => {}
                    ReplayStatus::Failed if first.is_some() && first == row.index => {}
                    _ => return Err("Verdict lacks matching evidence"),
                }
            }
            if pair.baseline.schedule != pair.candidate.schedule {
                return Err("Different schedules on the same release");
            }
            match (reference.clock.as_str(), &pair.baseline.schedule) {
                ("none", None) => {}
                ("none", Some(_)) => return Err("Unexpected schedule without a clock"),
                (_, None) => return Err("Missing clock schedule"),
                (_, Some(schedule)) => {
                    if Some(schedule.budget())
                        != reference.schedule.as_ref().map(ReplaySchedule::budget)
                    {
                        return Err("Different schedule budget");
                    }
                    schedule.validate(budget.operations)?;
                }
            }
            if pair.baseline.actual != pair.candidate.actual {
                return Err("Different observations on the same release");
            }
        }
        if self.after.baseline.actual != reference.expected {
            return Err("Repaired release differs from the expectation");
        }
        if reference.actual == reference.expected {
            return Ok(Detection::NotTriggered);
        }
        use ReplayStatus::*;
        Ok(match (reference.status, self.before.candidate.status) {
            (Failed, Failed) => Detection::Both,
            (Passed, Failed) => Detection::CandidateOnly,
            (Failed, Passed) => Detection::BaselineOnly,
            (Passed, Passed) => Detection::Neither,
        })
    }
}

#[cfg(test)]
mod schedule_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(super) fn trial() -> PairedRegression {
        let control: ReplayEvidence = serde_json::from_value(json!({
            "seed":42, "input":[1,2], "clock":"none", "predicate":"even",
            "budget":{"runs":1, "operations":2, "path":"0", "shrink":false},
            "calls":1,"checks":1,"executions":2,"actual":[false,true],
            "expected":[false,true],"status":"passed","index":null
        }))
        .unwrap();
        let mut buggy = control.clone();
        buggy.actual[1] = json!(false);
        let mut detected = buggy.clone();
        detected.status = ReplayStatus::Failed;
        detected.index = Some(1);
        PairedRegression {
            before: ReplayPair {
                baseline: buggy,
                candidate: detected,
            },
            after: ReplayPair {
                baseline: control.clone(),
                candidate: control,
            },
        }
    }

    #[test]
    fn classify_disagreement_only_when_there_is_a_real_mismatch() {
        let mut p = trial();
        assert_eq!(p.classify(), Ok(Detection::CandidateOnly));
        p.before.baseline.index = Some(1);
        assert_eq!(p.classify(), Ok(Detection::CandidateOnly));
        p.before.baseline.status = ReplayStatus::Failed;
        assert_eq!(p.classify(), Ok(Detection::Both));
        p.before.baseline.status = ReplayStatus::Passed;
        std::mem::swap(&mut p.before.baseline, &mut p.before.candidate);
        assert_eq!(p.classify(), Ok(Detection::BaselineOnly));
        p.before.baseline = p.before.candidate.clone();
        assert_eq!(p.classify(), Ok(Detection::Neither));
        p.before = p.after;
        p.after = trial().after;
        assert_eq!(p.classify(), Ok(Detection::NotTriggered));
    }

    #[test]
    fn refuse_drift_in_any_control() {
        let changes: &[fn(&mut ReplayEvidence)] = &[
            |r| r.input.swap(0, 1),
            |r| r.seed += 1,
            |r| r.clock.push('x'),
            |r| r.predicate.push('x'),
            |r| r.budget.runs += 1,
            |r| r.budget.shrink = true,
            |r| r.budget.path.push('1'),
            |r| r.budget.operations += 1,
            |r| r.checks = 0,
            |r| r.calls = 2,
            |r| r.executions -= 1,
            |r| r.expected.swap(0, 1),
            |r| r.actual.swap(0, 1),
            |r| r.index = Some(0),
        ];
        for change in changes {
            let mut p = trial();
            change(&mut p.after.candidate);
            assert!(p.classify().is_err());
        }
        let mut p = trial();
        p.before.candidate.index = Some(0);
        assert!(p.classify().is_err());
        let mut p = trial();
        p.after.baseline.actual[1] = json!(false);
        p.after.candidate.actual[1] = json!(false);
        assert!(p.classify().is_err());
    }
}
