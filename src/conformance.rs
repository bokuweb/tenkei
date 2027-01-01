//! Compare public observations along finite Quint histories.

use crate::{Mismatch, Step, compare};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize)]
pub struct Execution {
    pub steps: Vec<Step>,
    pub observations: Vec<Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Coverage {
    /// SHA-256 of each distinct required value in compact JSON with sorted object keys.
    #[serde(deserialize_with = "read_ids")]
    pub ids: BTreeSet<String>,
    pub total: usize,
    pub matched: usize,
    pub missing: Vec<Value>,
    pub unexpected: Vec<Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Divergence {
    pub history: usize,
    pub command: Value,
    pub mismatch: Mismatch,
}

#[must_use = "a report can hold divergences. Check passed()"]
#[derive(Debug, Deserialize, Serialize)]
pub struct Report {
    pub law: String,
    pub histories: usize,
    /// Distinct ordered sequences that matched a driver, excluding reference-only traces.
    #[serde(rename = "historyIds", deserialize_with = "read_ids")]
    pub history_ids: BTreeSet<String>,
    pub matched: usize,
    pub states: Coverage,
    pub transitions: Coverage,
    pub divergences: Vec<Divergence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<ReportStatus>,
    #[serde(rename = "coverageLoss", skip_serializing_if = "Option::is_none")]
    pub coverage_loss: Option<CoverageLoss>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReportStatus {
    Passed,
    Failed,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageLoss {
    pub states: BTreeSet<String>,
    pub transitions: BTreeSet<String>,
    pub histories: BTreeSet<String>,
}

impl CoverageLoss {
    pub fn is_empty(&self) -> bool {
        self.states.is_empty() && self.transitions.is_empty() && self.histories.is_empty()
    }
}

fn valid_coverage_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn valid_coverage_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> bool {
    let mut previous = "";
    for id in ids {
        if id <= previous || !valid_coverage_id(id) {
            return false;
        }
        previous = id;
    }
    true
}

fn read_ids<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeSet<String>, D::Error> {
    let ids = Vec::<String>::deserialize(input)?;
    if !valid_coverage_ids(ids.iter().map(String::as_str)) {
        return Err(serde::de::Error::custom(
            "Expected sorted, distinct lowercase SHA-256 coverage IDs",
        ));
    }
    Ok(ids.into_iter().collect())
}

impl Coverage {
    fn complete(&self) -> bool {
        self.matched == self.total
            && self.total == self.ids.len()
            && self.missing.is_empty()
            && self.unexpected.is_empty()
            && self.ids.iter().all(|id| valid_coverage_id(id))
    }
}

impl Report {
    /// Reject reports that cannot establish full coverage for the requested law.
    pub fn validate_baseline(&self, law: &str) -> Result<(), &'static str> {
        if law.trim().is_empty() || self.law != law {
            return Err("Coverage baseline must describe the same law");
        }
        if !self.passed() {
            return Err("Expected a complete passing coverage report");
        }
        Ok(())
    }

    /// Compare two passing runs of one law. Added coverage is allowed.
    pub fn missing_from(&self, baseline: &Report) -> Result<CoverageLoss, &'static str> {
        baseline.validate_baseline(&self.law)?;
        self.validate_baseline(&self.law)?;
        Ok(CoverageLoss {
            histories: &baseline.history_ids - &self.history_ids,
            states: &baseline.states.ids - &self.states.ids,
            transitions: &baseline.transitions.ids - &self.transitions.ids,
        })
    }

    /// All responses matched and every required observation and edge was covered.
    pub fn passed(&self) -> bool {
        self.status != Some(ReportStatus::Failed)
            && self.histories > 0
            && self.histories == self.matched
            && !self.history_ids.is_empty()
            && self.history_ids.len() <= self.matched
            && self.history_ids.iter().all(|id| valid_coverage_id(id))
            && self.divergences.is_empty()
            && self.states.total > 0
            && self.states.complete()
            && self.transitions.complete()
            && self
                .coverage_loss
                .as_ref()
                .is_none_or(CoverageLoss::is_empty)
    }
}

/// Run each history with a fresh driver. The driver sees commands only.
/// Stop a divergent history at the first mismatch and continue with the next one.
/// Reference histories add coverage requirements without invoking the driver.
pub fn replay<D>(
    law: &str,
    histories: Vec<Vec<Step>>,
    reference: &[Vec<Step>],
    mut create_driver: impl FnMut() -> D,
) -> Result<Report, Box<dyn std::error::Error>>
where
    D: FnMut(&Value) -> Result<Value, Box<dyn std::error::Error>>,
{
    if law.trim().is_empty()
        || histories.is_empty()
        || histories.iter().chain(reference).any(Vec::is_empty)
    {
        return Err("Expected a law and nonempty histories".into());
    }
    let mut executions = Vec::with_capacity(histories.len());
    for (history, steps) in histories.into_iter().enumerate() {
        let mut driver = create_driver();
        let mut observations = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            let actual = driver(&step.command).map_err(|error| {
                format!(
                    "history {history}, step {index}, command {}: {error}",
                    step.command
                )
            })?;
            let matched = actual == step.expected;
            observations.push(actual);
            if !matched {
                break;
            }
        }
        executions.push(Execution {
            steps,
            observations,
        });
    }
    Ok(check(law, &executions, reference)?)
}

#[derive(Default)]
struct Observed {
    model: BTreeMap<String, Value>,
    matched: BTreeSet<String>,
    actual: BTreeMap<String, Value>,
}

impl Observed {
    fn expect(&mut self, mut value: Value) {
        value.sort_all_objects();
        self.model.insert(value.to_string(), value);
    }

    fn observe(&mut self, mut value: Value, matched: bool) {
        value.sort_all_objects();
        let key = value.to_string();
        if matched {
            self.matched.insert(key.clone());
        }
        self.actual.insert(key, value);
    }

    fn finish(self) -> Coverage {
        let unexpected = self
            .actual
            .into_iter()
            .filter_map(|(key, value)| (!self.model.contains_key(&key)).then_some(value))
            .collect();
        Coverage {
            ids: self
                .model
                .keys()
                .map(|key| format!("{:x}", Sha256::digest(key.as_bytes())))
                .collect(),
            total: self.model.len(),
            matched: self.matched.len(),
            missing: self
                .model
                .into_iter()
                .filter_map(|(key, value)| (!self.matched.contains(&key)).then_some(value))
                .collect(),
            unexpected,
        }
    }
}

fn transition(from: &Value, command: &Value, to: &Value) -> Value {
    serde_json::json!({ "from": from, "command": command, "to": to })
}

/// Only the matching prefix of each execution earns coverage. The first differing
/// observation remains evidence even if a different history covers that edge.
pub fn check(
    law: &str,
    executions: &[Execution],
    reference: &[Vec<Step>],
) -> Result<Report, &'static str> {
    if law.trim().is_empty() || executions.is_empty() {
        return Err("Expected a law and at least one execution");
    }
    let mut states = Observed::default();
    let mut transitions = Observed::default();
    for steps in reference
        .iter()
        .chain(executions.iter().map(|run| &run.steps))
    {
        if steps.is_empty() {
            return Err("Missing initial state");
        }
        for (index, step) in steps.iter().enumerate() {
            states.expect(step.expected.clone());
            if index > 0 {
                transitions.expect(transition(
                    &steps[index - 1].expected,
                    &step.command,
                    &step.expected,
                ));
            }
        }
    }
    let mut history_ids = BTreeSet::new();
    let mut divergences = Vec::new();
    for (
        history,
        Execution {
            steps,
            observations,
        },
    ) in executions.iter().enumerate()
    {
        if observations.len() > steps.len() {
            return Err("Observation without a command");
        }
        let expected: Vec<_> = steps.iter().map(|step| step.expected.clone()).collect();
        let mismatch = compare(law, &expected, observations).err();
        for (index, actual) in observations.iter().enumerate() {
            let matched = mismatch.as_ref().is_none_or(|m| m.step > index);
            states.observe(actual.clone(), matched);
            if index > 0 {
                transitions.observe(
                    transition(&observations[index - 1], &steps[index].command, actual),
                    matched,
                );
            }
            if !matched {
                break;
            }
        }
        if let Some(mismatch) = mismatch {
            divergences.push(Divergence {
                history,
                command: steps[mismatch.step].command.clone(),
                mismatch,
            });
        } else {
            let mut history = serde_json::to_value(steps).map_err(|_| "Invalid history")?;
            history.sort_all_objects();
            history_ids.insert(format!("{:x}", Sha256::digest(history.to_string())));
        }
    }
    Ok(Report {
        status: None,
        coverage_loss: None,
        law: law.into(),
        histories: executions.len(),
        history_ids,
        matched: executions.len() - divergences.len(),
        states: states.finish(),
        transitions: transitions.finish(),
        divergences,
    })
}

/// Enumerate fixed-length action sequences in declaration order. Each run also
/// observes every prefix, including reset. Reject oversized suites before allocation.
pub fn action_paths(
    actions: usize,
    depth: usize,
    limit: usize,
) -> Result<Vec<Vec<usize>>, &'static str> {
    if actions == 0 || !(1..=64).contains(&depth) || !(1..=4096).contains(&limit) {
        return Err("Expected actions, depth 1..64 and a history limit 1..4096");
    }
    let count = actions
        .checked_pow(depth as u32)
        .filter(|&count| count <= limit)
        .ok_or("Action sequences exceed the history limit")?;
    let mut sequences = Vec::with_capacity(count);
    for mut index in 0..count {
        let mut sequence = vec![0; depth];
        for action in sequence.iter_mut().rev() {
            *action = index % actions;
            index /= actions;
        }
        sequences.push(sequence);
    }
    Ok(sequences)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mismatch_round_trip_distinguishes_null_from_a_missing_field() {
        for (expected, actual) in [
            (json!({"x": null}), json!({})),
            (json!({}), json!({"x": null})),
        ] {
            let failed = check(
                "null",
                &[Execution {
                    steps: vec![Step {
                        command: json!("start"),
                        expected,
                    }],
                    observations: vec![actual],
                }],
                &[],
            )
            .unwrap();
            let saved = serde_json::to_value(&failed).unwrap();
            let decoded: Report = serde_json::from_value(saved).unwrap();
            assert_eq!(
                decoded.divergences[0].mismatch,
                failed.divergences[0].mismatch
            );
        }
    }

    #[test]
    fn action_product_is_ordered_and_never_truncated() {
        assert_eq!(
            action_paths(2, 2, 4).unwrap(),
            [[0, 0], [0, 1], [1, 0], [1, 1]]
        );
        assert!(action_paths(2, 2, 3).is_err());
        assert!(action_paths(10, 64, 10).is_err());
    }

    fn steps() -> Vec<Step> {
        ["start", "buy", "retry"]
            .into_iter()
            .zip([1, 0, 0])
            .map(|(command, expected)| Step {
                command: json!(command),
                expected: json!(expected),
            })
            .collect()
    }

    fn successful_run(steps: Vec<Step>) -> Execution {
        let observations = steps.iter().map(|step| step.expected.clone()).collect();
        Execution {
            steps,
            observations,
        }
    }

    #[test]
    fn reviewed_history_preserves_order_and_repeated_self_loops() {
        let run = |commands: &[&str]| {
            successful_run(
                commands
                    .iter()
                    .map(|command| Step {
                        command: json!(command),
                        expected: json!(0),
                    })
                    .collect(),
            )
        };
        let original = ["start", "reserve", "retry", "retry"];
        let baseline = check("stock", &[run(&original)], &[]).unwrap();
        for changed in [
            &["start", "retry", "reserve", "retry"][..],
            &["start", "reserve", "retry"][..],
        ] {
            let candidate = check("stock", &[run(changed)], &[]).unwrap();
            let loss = candidate.missing_from(&baseline).unwrap();
            assert!(loss.states.is_empty() && loss.transitions.is_empty());
            assert_eq!(loss.histories, baseline.history_ids);
            assert!(!loss.is_empty(), "accepted {changed:?}");
            let reference_only = check("stock", &[run(changed)], &[run(&original).steps]).unwrap();
            assert_eq!(reference_only.missing_from(&baseline).unwrap(), loss);
            let extended = check("stock", &[run(changed), run(&original)], &[]).unwrap();
            assert!(extended.missing_from(&baseline).unwrap().is_empty());
        }
    }

    #[test]
    fn equal_counts_do_not_hide_a_replaced_command() {
        let baseline = check("buy", &[successful_run(steps())], &[]).unwrap();
        let mut replacement = steps();
        replacement[2].command = json!("cancel");
        let current = check("buy", &[successful_run(replacement)], &[]).unwrap();
        assert_eq!(current.transitions.total, baseline.transitions.total);
        let loss = current.missing_from(&baseline).unwrap();
        assert!(loss.states.is_empty());
        assert_eq!(
            loss.transitions,
            BTreeSet::from([
                "64e90a453e156ff616e1333f5320eb8df9f441e5403b57c538ad7e3e6ea9dc2a".into()
            ])
        );
    }

    #[test]
    fn compares_nested_states_independently_of_key_and_history_order() {
        let run = |value| {
            successful_run(vec![Step {
                command: json!("start"),
                expected: value,
            }])
        };
        let old = run(json!({"z": 0, "a": {"z": 2, "a": 1}}));
        let baseline = check("buy", &[old, successful_run(steps())], &[]).unwrap();
        let same = run(json!({"a": {"a": 1, "z": 2}, "z": 0}));
        let extended = check("buy", &[successful_run(steps()), run(json!(7)), same], &[]).unwrap();
        assert!(extended.missing_from(&baseline).unwrap().is_empty());
        let changed = check("buy", &[successful_run(steps()), run(json!(7))], &[]).unwrap();
        assert_eq!(changed.states.total, baseline.states.total);
        let loss = changed.missing_from(&baseline).unwrap();
        assert_eq!(
            loss.states,
            BTreeSet::from([
                "46d53c4304435e89baf03454d66a45c7f4114424fdada811fb91bb68d1bfd12c".into()
            ])
        );
        assert!(loss.transitions.is_empty());
    }

    #[test]
    fn only_complete_reports_for_one_law_can_be_compared() {
        let report = check("buy", &[successful_run(steps())], &[]).unwrap();
        let mut malformed = json!(report);
        let ids = malformed["states"]["ids"].as_array_mut().unwrap();
        ids.push(ids.last().unwrap().clone());
        assert!(serde_json::from_value::<Report>(malformed).is_err());
        let mut baseline: Report = serde_json::from_value(json!(report)).unwrap();
        assert!(report.missing_from(&baseline).unwrap().is_empty());
        assert!(baseline.validate_baseline("refund").is_err());
        baseline.states.ids.pop_first();
        assert!(report.missing_from(&baseline).is_err());
        baseline.states.ids.insert("A".repeat(64));
        assert!(report.missing_from(&baseline).is_err());

        let failed = check(
            "buy",
            &[Execution {
                steps: steps(),
                observations: vec![],
            }],
            &[],
        )
        .unwrap();
        assert!(report.missing_from(&failed).is_err());
        assert!(failed.missing_from(&report).is_err());
    }

    #[test]
    fn replay_uses_fresh_drivers_and_stops_at_first_difference() {
        let mut runs = 0;
        let report = replay("buy", vec![steps(), steps()], &[], || {
            runs += 1;
            let broken = runs == 1;
            let mut stock = 1;
            move |command| {
                if command == "buy" && !broken {
                    stock -= 1;
                }
                assert!(!broken || command != "retry");
                Ok(json!(stock))
            }
        })
        .unwrap();
        assert_eq!(runs, 2);
        assert_eq!(report.matched, 1);
        assert!(!report.passed());
        assert_eq!(report.divergences[0].history, 0);
        let error = replay("buy", vec![steps()], &[], || |_| Err("offline".into())).unwrap_err();
        assert!(error.to_string().contains("history 0, step 0"));
    }

    #[test]
    fn deduplicates_loops_but_retains_failed_routes() {
        let good = Execution {
            steps: steps(),
            observations: vec![json!(1), json!(0), json!(0)],
        };
        let bad = Execution {
            steps: steps(),
            observations: vec![json!(1), json!(1), json!(0)],
        };
        let report = check("retry", &[bad, good], &[]).unwrap();
        assert_eq!((report.matched, report.histories), (1, 2));
        assert_eq!(
            (report.transitions.matched, report.transitions.total),
            (2, 2)
        );
        assert_eq!(
            report.transitions.unexpected,
            [json!({"from":1,"command":"buy","to":1})]
        );
        assert!(report.states.unexpected.is_empty());
        assert_eq!(report.divergences[0].mismatch.step, 1);
    }

    #[test]
    fn distinguishes_an_untested_edge_from_a_missing_response() {
        let mut prefix = steps();
        prefix.pop();
        let run = Execution {
            steps: prefix,
            observations: vec![json!(1), json!(0)],
        };
        let report = check("buy", &[run], &[steps()]).unwrap();
        assert!(report.divergences.is_empty());
        assert!(!report.passed());
        assert_eq!(report.transitions.missing[0]["command"], "retry");
        let incomplete = Execution {
            steps: steps(),
            observations: vec![json!(1)],
        };
        let report = check("buy", &[incomplete], &[]).unwrap();
        assert_eq!(report.divergences[0].command, "buy");
        assert_eq!(report.states.missing, [json!(0)]);
        assert_eq!(report.transitions.matched, 0);
        assert!(check("buy", &[], &[]).is_err());
    }
}
