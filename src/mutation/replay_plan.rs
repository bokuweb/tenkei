use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

/// One reached mutant. An empty detector set means every runner missed it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MutationOutcome {
    pub site: NonZeroU32,
    pub detected_by: BTreeSet<String>,
    /// Optional observation labels by runner, including misses.
    #[serde(default)]
    pub observations: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutationHistory {
    pub id: String,
    pub outcomes: Vec<MutationOutcome>,
}

/// Mutation numbers are local to one source revision.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutationCoverage {
    pub targets: Vec<NonZeroU32>,
    pub histories: Vec<MutationHistory>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MutationReplay {
    pub id: String,
    pub sites: Vec<NonZeroU32>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MutationReplayPlan {
    pub selected: Vec<MutationReplay>,
    pub unreached: Vec<NonZeroU32>,
}

impl MutationCoverage {
    /// Greedy set cover over (site, detector set) pairs. Preserve disagreement
    /// even when a different history kills the same mutant on every runner.
    /// Ties use the history id. The result need not be a minimum cover.
    pub fn replay_plan(&self) -> Result<MutationReplayPlan, &'static str> {
        let targets: BTreeSet<_> = self.targets.iter().copied().collect();
        if targets.len() != self.targets.len() {
            return Err("Duplicate target site");
        }
        let mut unreached = targets.clone();
        let mut ids = BTreeSet::new();
        let mut ranked = BTreeSet::new();
        let mut gains = Vec::new();
        let mut witnesses: BTreeMap<&MutationOutcome, Vec<usize>> = BTreeMap::new();
        for (index, history) in self.histories.iter().enumerate() {
            let id = history.id.as_str();
            if id.trim().is_empty() || !ids.insert(id) {
                return Err("Expected distinct nonempty history ids");
            }
            let gain = history.outcomes.len();
            ranked.insert((Reverse(gain), id, index));
            gains.push(gain);
            let mut sites = BTreeSet::new();
            for outcome in &history.outcomes {
                if !targets.contains(&outcome.site) || !sites.insert(outcome.site) {
                    return Err("Expected each target at most once per history");
                }
                if outcome
                    .detected_by
                    .iter()
                    .chain(outcome.observations.keys())
                    .any(|name| name.trim().is_empty())
                {
                    return Err("Empty detector name");
                }
                if outcome
                    .observations
                    .values()
                    .any(|label| label.trim().is_empty())
                {
                    return Err("Empty observation label");
                }
                unreached.remove(&outcome.site);
                witnesses.entry(outcome).or_default().push(index);
            }
        }

        let mut selected = Vec::new();
        while let Some((Reverse(gain), id, index)) = ranked.pop_first() {
            if gain == 0 {
                break;
            }
            let mut sites = Vec::with_capacity(gain);
            for outcome in &self.histories[index].outcomes {
                if let Some(indices) = witnesses.remove(outcome) {
                    sites.push(outcome.site);
                    for other in indices {
                        if other == index {
                            continue;
                        }
                        let name = self.histories[other].id.as_str();
                        let count = &mut gains[other];
                        ranked.remove(&(Reverse(*count), name, other));
                        *count -= 1;
                        ranked.insert((Reverse(*count), name, other));
                    }
                }
            }
            sites.sort_unstable();
            selected.push(MutationReplay {
                id: id.to_owned(),
                sites,
            });
        }
        Ok(MutationReplayPlan {
            selected,
            unreached: unreached.into_iter().collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disagreement_and_misses_survive_compaction_and_input_reordering() {
        let mut coverage: MutationCoverage = serde_json::from_str(r#"{
            "targets":[4,3,2,1],
            "histories":[
                {"id":"z","outcomes":[{"site":1,"detectedBy":["a","b"]}]},
                {"id":"both","outcomes":[{"site":1,"detectedBy":["b","a"]},{"site":2,"detectedBy":[]}]},
                {"id":"one","outcomes":[{"site":1,"detectedBy":["a"]}]},
                {"id":"miss","outcomes":[{"site":1,"detectedBy":[]}]}
            ]
        }"#).unwrap();
        let first = coverage.replay_plan().unwrap();
        assert_eq!(
            first
                .selected
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            ["both", "miss", "one"]
        );
        assert_eq!(first.unreached, [3, 4].map(|n| NonZeroU32::new(n).unwrap()));
        coverage.histories.reverse();
        assert_eq!(coverage.replay_plan().unwrap(), first);
    }

    #[test]
    fn preserve_distinct_observations_for_the_same_detectors() {
        let coverage: MutationCoverage = serde_json::from_str(r#"{
            "targets":[1],
            "histories":[
              {"id":"effect","outcomes":[{"site":1,"detectedBy":["a"],"observations":{"a":"callback"}}]},
              {"id":"error","outcomes":[{"site":1,"detectedBy":["a"],"observations":{"a":"TypeError"}}]},
              {"id":"repeat","outcomes":[{"site":1,"detectedBy":["a"],"observations":{"a":"TypeError"}}]},
              {"id":"unknown","outcomes":[{"site":1,"detectedBy":["a"]}]}
            ]
        }"#).unwrap();
        let plan = coverage.replay_plan().unwrap();
        assert_eq!(
            plan.selected
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["effect", "error", "unknown"]
        );
    }

    #[test]
    fn an_empty_history_does_not_claim_reach() {
        let coverage: MutationCoverage =
            serde_json::from_str(r#"{"targets":[1],"histories":[{"id":"empty","outcomes":[]}]}"#)
                .unwrap();
        let plan = coverage.replay_plan().unwrap();
        assert!(plan.selected.is_empty());
        assert_eq!(plan.unreached, coverage.targets);
    }

    #[test]
    fn every_small_matrix_keeps_all_observations() {
        // Three histories x two sites. Each cell is unreached, missed, or
        // detected by A, B, or both.
        for mut code in 0..5_u32.pow(6) {
            let targets = [1, 2].map(|n| NonZeroU32::new(n).unwrap());
            let histories = ["a", "b", "c"].map(|id| {
                let mut outcomes = vec![];
                for site in targets {
                    let state = code % 5;
                    code /= 5;
                    if state != 0 {
                        let detected_by = ["A", "B"]
                            .into_iter()
                            .enumerate()
                            .filter(|(i, _)| (state - 1) & (1 << i) != 0)
                            .map(|(_, name)| name.to_owned())
                            .collect();
                        outcomes.push(MutationOutcome {
                            site,
                            detected_by,
                            observations: BTreeMap::new(),
                        });
                    }
                }
                MutationHistory {
                    id: id.to_owned(),
                    outcomes,
                }
            });
            let mut coverage = MutationCoverage {
                targets: targets.to_vec(),
                histories: histories.into(),
            };
            let observations = |c: &MutationCoverage| {
                c.histories
                    .iter()
                    .flat_map(|h| h.outcomes.iter().cloned())
                    .collect::<BTreeSet<_>>()
            };
            let all = observations(&coverage);
            let plan = coverage.replay_plan().unwrap();
            coverage.histories.retain_mut(|h| {
                let Some(replay) = plan.selected.iter().find(|r| r.id == h.id) else {
                    return false;
                };
                h.outcomes.retain(|o| replay.sites.contains(&o.site));
                true
            });
            assert_eq!(
                plan.selected.iter().map(|r| r.sites.len()).sum::<usize>(),
                all.len()
            );
            assert_eq!(observations(&coverage), all);
            assert_eq!(coverage.replay_plan().unwrap().unreached, plan.unreached);
        }
    }
}
