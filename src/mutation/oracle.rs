use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Witness {
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ordinary: bool,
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
    failures: BTreeSet<Witness>,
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
    let [first, repeat]: [Run; 2] = serde_json::from_str(runs)?;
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
