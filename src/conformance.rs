//! Compare public observations along finite Quint histories.

use crate::{Mismatch, Step, compare};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Deserialize)]
pub struct Execution {
    pub steps: Vec<Step>,
    pub observations: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub struct Coverage {
    pub total: usize,
    pub matched: usize,
    pub missing: Vec<Value>,
    pub unexpected: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub struct Divergence {
    pub history: usize,
    pub command: Value,
    pub mismatch: Mismatch,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub law: String,
    pub histories: usize,
    pub matched: usize,
    pub states: Coverage,
    pub transitions: Coverage,
    pub divergences: Vec<Divergence>,
}

impl Report {
    /// All responses matched and every required observation and edge was covered.
    pub fn passed(&self) -> bool {
        self.divergences.is_empty()
            && self.states.missing.is_empty()
            && self.transitions.missing.is_empty()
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
    fn expect(&mut self, value: Value) {
        self.model.insert(value.to_string(), value);
    }

    fn observe(&mut self, value: Value, matched: bool) {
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
        }
    }
    Ok(Report {
        law: law.into(),
        histories: executions.len(),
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
