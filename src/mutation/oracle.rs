use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Reproduce the Oracles 0.0.7 operator survey. Each source continues
/// the same stream, independently of the property's campaign seed.
pub struct OracleSurvey(f64);

impl Default for OracleSurvey {
    fn default() -> Self {
        Self(20_251_102.0)
    }
}

impl OracleSurvey {
    pub fn shuffle(&mut self, indices: &mut [u32]) {
        const MODULUS: f64 = 2_147_483_648.0;
        for i in (1..indices.len()).rev() {
            // Match JavaScript Number rounding after multiplication, before
            // addition. Integer arithmetic or a fused operation changes draws.
            self.0 = (self.0 * 1_103_515_245.0 + 12_345.0) % MODULUS;
            let j = (self.0 / MODULUS * (i + 1) as f64) as usize;
            indices.swap(i, j);
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Witness {
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ordinary: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    random: bool,
    id: String,
    law: String,
    seed: i64,
    path: String,
    unit: Option<String>,
    checkpoint: String,
    difference: String,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Run {
    passed: bool,
    timeout: bool,
    loaded: bool,
    failures: Vec<Witness>,
}

#[derive(Serialize)]
struct Judgment {
    outcome: &'static str,
    laws: BTreeSet<String>,
    evidence: BTreeSet<Witness>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    ordinary_evidence: BTreeSet<Witness>,
}

/// Compare independent runs before crediting a law. An ordinary Vitest
/// assertion can explain a survivor but cannot stand in for a law.
pub fn judge_oracle_runs(runs: &str) -> serde_json::Result<String> {
    let [mut first, mut repeat]: [Run; 2] = serde_json::from_str(runs)?;
    // Parallel workers can finish in either order. A missing occurrence still
    // changes the replay, even if the remaining witness is identical.
    first.failures.sort_unstable();
    repeat.failures.sort_unstable();
    let mut outcome = if first.timeout || repeat.timeout {
        "timeout"
    } else if first != repeat {
        "nondeterministic"
    } else if !first.loaded {
        "unreached"
    } else if first.passed && first.failures.is_empty() {
        "survived"
    } else if !first.passed && !first.failures.is_empty() {
        "killed"
    } else {
        "invalid"
    };
    let (ordinary_evidence, evidence): (BTreeSet<_>, BTreeSet<_>) = if outcome == "killed" {
        first.failures.into_iter().partition(|w| w.ordinary)
    } else {
        Default::default()
    };
    if !ordinary_evidence.is_empty() && evidence.is_empty() {
        outcome = "survived";
    }
    let laws = evidence.iter().map(|failure| failure.law.clone()).collect();
    serde_json::to_string(&Judgment {
        outcome,
        laws,
        evidence,
        ordinary_evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn survey_replays_across_source_boundaries() {
        let mut survey = OracleSurvey::default();
        for expected in [[0, 6, 2, 1, 3, 4, 5, 7], [2, 6, 3, 4, 5, 7, 0, 1]] {
            survey.shuffle(&mut []);
            survey.shuffle(&mut [0]);
            let mut indices = [0, 1, 2, 3, 4, 5, 6, 7];
            survey.shuffle(&mut indices);
            assert_eq!(indices, expected);
        }
    }

    #[test]
    fn parallel_failure_order_is_free_but_multiplicity_must_match() {
        let run = |ids: &[&str]| {
            let failures: Vec<_> = ids
                .iter()
                .map(|id| {
                    json!({
                        "file":"a.ts","id":id,"law":"cost","seed":42,"path":"0",
                        "checkpoint":"sum","difference":"extra"
                    })
                })
                .collect();
            json!({"passed":false,"loaded":true,"timeout":false,"failures":failures})
        };
        let first = run(&["a", "b", "a"]);
        for (ids, expected) in [
            (vec!["a", "a", "b"], "killed"),
            (vec!["a", "b"], "nondeterministic"),
            (vec!["a", "b", "b"], "nondeterministic"),
        ] {
            let pair = json!([first, run(&ids)]);
            let result: Value =
                serde_json::from_str(&judge_oracle_runs(&pair.to_string()).unwrap()).unwrap();
            assert_eq!(result["outcome"], expected);
        }
    }

    #[test]
    fn project_identity_and_ordinary_failures() {
        let run = |project, ordinary| {
            json!({
                "passed": false, "loaded": true, "timeout": false,
                "failures": [{"file":"a.ts","project":project,"ordinary":ordinary,
                 "id":"total","law":"cost","seed":42,"path":"0","checkpoint":"sum","difference":"extra"}]
            })
        };
        let judge = |a, b| -> Value {
            serde_json::from_str(&judge_oracle_runs(&json!([a, b]).to_string()).unwrap()).unwrap()
        };
        let east = run("east", true);
        let result = judge(east.clone(), east.clone());
        assert_eq!(result["outcome"], "survived");
        assert_eq!(result["laws"], json!([]));
        assert_eq!(result["ordinary_evidence"][0]["project"], "east");
        assert_eq!(
            judge(east, run("west", true))["outcome"],
            "nondeterministic"
        );
        let law = run("east", false);
        assert_eq!(judge(law.clone(), law)["outcome"], "killed");
    }
}
