use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::evidence::ObservationRoute;

use super::{RuntimeEvidence, SiteCount, classification::valid_site};

const CALL_FLOOR: u64 = 100_000;
const CLEAN_CALL_MULTIPLIER: u64 = 100;

/// A call limit selected for one synchronous execution route.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallBudget {
    pub key: ObservationRoute,
    pub active_site: String,
    pub limit: u64,
    #[serde(default, skip_serializing_if = "CallBudgetBaseline::is_stable")]
    pub baseline: CallBudgetBaseline,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallBudgetBaseline {
    #[default]
    Stable,
    Clocked,
    Unstable,
}

impl CallBudgetBaseline {
    fn is_stable(&self) -> bool {
        *self == Self::Stable
    }
}

impl CallBudget {
    pub(super) fn is_valid(&self) -> bool {
        valid_route(&self.key) && valid_site(&self.active_site) && self.limit < u64::MAX
    }
}

/// The first blocked comparison and the selected infections observed before it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallCut {
    pub key: ObservationRoute,
    pub active_site: String,
    pub limit: u64,
    pub evaluations: u64,
    pub selected_infections: u64,
}

/// Native host transport. A descendant's cutoff does not judge its parent.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessCallCut {
    pub pid: u32,
    pub cut: CallCut,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clocked: bool,
}

pub(super) fn valid_route(key: &ObservationRoute) -> bool {
    !key.law.trim().is_empty() && !key.test.trim().is_empty() && key.route.is_reproducible()
}

/// Derive limits from the maximum clean work of each explicitly bounded route.
pub fn call_budgets(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
) -> Vec<CallBudget> {
    scoped_call_budgets(site, first, repeat, None)
}

/// Derive route budgets using the registration file's maximum clean test work.
pub fn call_budgets_for_file(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    file_maximum: u128,
) -> Vec<CallBudget> {
    call_limit(file_maximum).map_or_else(Vec::new, |limit| {
        scoped_call_budgets(site, first, repeat, Some(limit))
    })
}

fn call_limit(calls: u128) -> Option<u64> {
    let scaled = calls
        .checked_mul(u128::from(CLEAN_CALL_MULTIPLIER))?
        .max(u128::from(CALL_FLOOR));
    let limit = u64::try_from(scaled).ok()?;
    limit.checked_add(1)?;
    Some(limit)
}

fn scoped_call_budgets(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    file_limit: Option<u64>,
) -> Vec<CallBudget> {
    if !valid_site(site) {
        return Vec::new();
    }
    first
        .keys()
        .chain(repeat.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|key| {
            let left = first.get(key);
            let right = repeat.get(key);
            let rows = [left, right].into_iter().flatten();
            if !valid_route(key)
                || !rows.clone().all(|row| {
                    row.bounded_calls
                        && row.active.is_none()
                        && row.is_valid()
                        && row.observation.key() == key
                })
                || !rows.clone().any(|row| {
                    row.sites
                        .get(site)
                        .is_some_and(|count| count.infections > 0)
                })
            {
                return None;
            }

            let limit = match file_limit {
                Some(limit) => limit,
                None => {
                    let calls = rows
                        .clone()
                        .try_fold(0, |largest, row| Some(largest.max(row.evaluation_count()?)))?;
                    call_limit(u128::from(calls))?
                }
            };
            let baseline = if rows.clone().any(|row| row.clocked) {
                CallBudgetBaseline::Clocked
            } else if left != right {
                CallBudgetBaseline::Unstable
            } else {
                CallBudgetBaseline::Stable
            };
            Some(CallBudget {
                key: key.clone(),
                active_site: site.to_owned(),
                limit,
                baseline,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnjudgedCallCutReason {
    ClockedBaseline,
    UnstableBaseline,
    ClockedExecution,
    UninfectedExecution,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallCutJudgment {
    Caught,
    Unjudged(UnjudgedCallCutReason),
}

/// Return a judgment for a receipt that matches a physical comparison limit.
pub fn judge_call_cut(
    cut: &CallCut,
    budgets: &[CallBudget],
    clocked_execution: bool,
) -> Option<CallCutJudgment> {
    let mut matches = budgets
        .iter()
        .filter(|budget| budget.key == cut.key && budget.active_site == cut.active_site);
    let budget = matches.next()?;
    if matches.next().is_some()
        || !budget.is_valid()
        || budget.limit != cut.limit
        || cut.evaluations != budget.limit + 1
        || cut.selected_infections > cut.limit
    {
        return None;
    }
    let reason = match budget.baseline {
        CallBudgetBaseline::Clocked => UnjudgedCallCutReason::ClockedBaseline,
        CallBudgetBaseline::Unstable => UnjudgedCallCutReason::UnstableBaseline,
        CallBudgetBaseline::Stable if clocked_execution => UnjudgedCallCutReason::ClockedExecution,
        CallBudgetBaseline::Stable if cut.selected_infections == 0 => {
            UnjudgedCallCutReason::UninfectedExecution
        }
        CallBudgetBaseline::Stable => return Some(CallCutJudgment::Caught),
    };
    Some(CallCutJudgment::Unjudged(reason))
}

/// Verify that a physical receipt from an unclocked execution judges the mutation.
pub fn validates_call_cut(cut: &CallCut, budgets: &[CallBudget]) -> bool {
    judge_call_cut(cut, budgets, false) == Some(CallCutJudgment::Caught)
}

pub(super) struct CallMeter {
    pub(super) key: ObservationRoute,
    budget: Option<CallBudget>,
    completed: u64,
    cut: Option<Box<CallCut>>,
}

impl CallMeter {
    pub(super) fn new(key: ObservationRoute, budget: Option<CallBudget>) -> Self {
        Self {
            key,
            budget,
            completed: 0,
            cut: None,
        }
    }

    pub(super) fn cut(&self) -> Option<&CallCut> {
        self.cut.as_deref()
    }

    pub(super) fn before_call(
        &mut self,
        sites: &BTreeMap<String, SiteCount>,
    ) -> Result<(), Box<CallCut>> {
        if let Some(cut) = &self.cut {
            return Err(cut.clone());
        }
        let Some(budget) = &self.budget else {
            return Ok(());
        };
        if self.completed < budget.limit {
            self.completed += 1;
            return Ok(());
        }
        let cut = Box::new(CallCut {
            key: budget.key.clone(),
            active_site: budget.active_site.clone(),
            limit: budget.limit,
            evaluations: self.completed + 1,
            selected_infections: sites
                .get(&budget.active_site)
                .map_or(0, |count| count.infections),
        });
        self.cut = Some(cut.clone());
        Err(cut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evidence::ObservationEvidence,
        mutation::{Comparison, MutationSwitch},
        registry::HistoryRoute,
    };

    const SITE: &str = "choice";

    fn key(history: &str) -> ObservationRoute {
        ObservationRoute {
            law: "test.law".into(),
            test: "test::route".into(),
            route: HistoryRoute::FixedHistory { id: history.into() },
        }
    }

    fn observations(key: ObservationRoute, result: bool) -> ObservationEvidence {
        ObservationEvidence::new(key, &[result.into()]).unwrap()
    }

    fn clean(executions: u64) -> RuntimeEvidence {
        let route = key("one");
        let mut switch = MutationSwitch::default();
        switch.enable_call_budget(route.clone(), None).unwrap();
        let _ = switch.choose(SITE, true, false);
        let mut evidence = switch.evidence(observations(route, true));
        evidence.sites.insert(
            "other".into(),
            SiteCount {
                evaluations: executions - 1,
                ..SiteCount::default()
            },
        );
        evidence
    }

    fn manifest(row: RuntimeEvidence) -> BTreeMap<ObservationRoute, RuntimeEvidence> {
        BTreeMap::from([(row.observation.key().clone(), row)])
    }

    #[test]
    fn stable_baselines_calibrate_a_floor_and_a_multiplier_for_all_calls() {
        for (calls, limit) in [(1, CALL_FLOOR), (1001, 100_100)] {
            let baseline = manifest(clean(calls));
            assert_eq!(
                call_budgets(SITE, &baseline, &baseline),
                [CallBudget {
                    key: key("one"),
                    active_site: SITE.into(),
                    limit,
                    baseline: CallBudgetBaseline::Stable,
                }],
            );
        }
        let saturated = manifest(clean(u64::MAX));
        assert!(call_budgets(SITE, &saturated, &saturated).is_empty());
    }

    #[test]
    fn file_limit_is_shared_while_route_eligibility_remains_independent() {
        let mut clocked = clean(3);
        clocked.observation = observations(key("two"), true);
        clocked.clocked = true;
        let mut unbounded = clean(7);
        unbounded.observation = observations(key("three"), true);
        unbounded.bounded_calls = false;
        let mut rows = manifest(clean(1));
        rows.extend(manifest(clocked));
        rows.extend(manifest(unbounded));

        let limits = call_budgets_for_file(SITE, &rows, &rows, 2_200);
        assert_eq!(
            limits
                .into_iter()
                .map(|budget| (budget.key, budget.limit, budget.baseline))
                .collect::<Vec<_>>(),
            [
                (key("one"), 220_000, CallBudgetBaseline::Stable),
                (key("two"), 220_000, CallBudgetBaseline::Clocked),
            ]
        );
    }

    #[test]
    fn file_limit_rejects_unrepresentable_maxima() {
        let rows = manifest(clean(1));
        let largest = u64::MAX / CLEAN_CALL_MULTIPLIER;
        let maximum = u128::from(largest);
        let budget = &call_budgets_for_file(SITE, &rows, &rows, maximum)[0];
        assert_eq!(budget.limit, largest * CLEAN_CALL_MULTIPLIER);
        assert!(budget.limit.checked_add(1).is_some());
        assert!(call_budgets_for_file(SITE, &rows, &rows, maximum + 1).is_empty());
        assert!(call_budgets_for_file(SITE, &rows, &rows, u128::MAX).is_empty());
    }

    #[test]
    fn calibration_rejects_unbounded_misattributed_and_uninfected_baselines() {
        let record = clean(10);
        let baseline = manifest(record.clone());
        assert!(call_budgets("other", &baseline, &baseline).is_empty());

        let mut ordinary = record.clone();
        ordinary.bounded_calls = false;
        let ordinary = manifest(ordinary);
        assert!(call_budgets(SITE, &ordinary, &ordinary).is_empty());
        let aliased = BTreeMap::from([(key("two"), record)]);
        assert!(call_budgets(SITE, &aliased, &aliased).is_empty());
    }

    #[test]
    fn a_clocked_or_unstable_baseline_uses_the_largest_measured_count_as_a_physical_limit() {
        let short = manifest(clean(1001));
        let long = manifest(clean(1011));
        let mut clocked = clean(1011);
        clocked.clocked = true;
        let clocked = manifest(clocked);
        let mut changed = clean(1011);
        changed.observation = observations(key("one"), false);
        let changed = manifest(changed);
        let absent = BTreeMap::new();

        for (first, repeat, limit, baseline, reason) in [
            (
                &short,
                &clocked,
                101_100,
                CallBudgetBaseline::Clocked,
                UnjudgedCallCutReason::ClockedBaseline,
            ),
            (
                &clocked,
                &short,
                101_100,
                CallBudgetBaseline::Clocked,
                UnjudgedCallCutReason::ClockedBaseline,
            ),
            (
                &clocked,
                &clocked,
                101_100,
                CallBudgetBaseline::Clocked,
                UnjudgedCallCutReason::ClockedBaseline,
            ),
            (
                &short,
                &long,
                101_100,
                CallBudgetBaseline::Unstable,
                UnjudgedCallCutReason::UnstableBaseline,
            ),
            (
                &long,
                &changed,
                101_100,
                CallBudgetBaseline::Unstable,
                UnjudgedCallCutReason::UnstableBaseline,
            ),
            (
                &short,
                &absent,
                100_100,
                CallBudgetBaseline::Unstable,
                UnjudgedCallCutReason::UnstableBaseline,
            ),
            (
                &absent,
                &short,
                100_100,
                CallBudgetBaseline::Unstable,
                UnjudgedCallCutReason::UnstableBaseline,
            ),
        ] {
            let budgets = call_budgets(SITE, first, repeat);
            assert_eq!(
                budgets,
                [CallBudget {
                    key: key("one"),
                    active_site: SITE.into(),
                    limit,
                    baseline,
                }],
            );
            let cut = CallCut {
                key: key("one"),
                active_site: SITE.into(),
                limit,
                evaluations: limit + 1,
                selected_infections: 1,
            };
            assert_eq!(
                judge_call_cut(&cut, &budgets, false),
                Some(CallCutJudgment::Unjudged(reason))
            );
            assert!(!validates_call_cut(&cut, &budgets));
        }
    }

    #[test]
    fn first_call_above_the_limit_is_sticky_and_does_not_change_counts() {
        let key = key("one");
        let budget = CallBudget {
            key: key.clone(),
            active_site: SITE.into(),
            limit: CALL_FLOOR,
            baseline: CallBudgetBaseline::Stable,
        };
        let mut switch = MutationSwitch::new(Some(SITE.into()));
        switch
            .enable_call_budget(key, Some(budget.clone()))
            .unwrap();
        assert!(!switch.try_choose(SITE, true, false).unwrap());
        for _ in 1..CALL_FLOOR {
            assert!(switch.try_choose("other", true, true).unwrap());
        }
        let cut = switch
            .try_compare(SITE, Comparison::Equal, Some(std::cmp::Ordering::Equal))
            .unwrap_err();
        assert_eq!(cut.evaluations, CALL_FLOOR + 1);
        assert_eq!(cut.selected_infections, 1);
        assert_eq!(switch.count(SITE).unwrap().evaluations, 1);
        assert_eq!(switch.try_choose("unknown", false, true), Err(cut.clone()));
        assert!(switch.count("unknown").is_none());
        assert!(validates_call_cut(&cut, std::slice::from_ref(&budget)));

        let mut invalid = cut.clone();
        invalid.key = self::key("two");
        assert!(!validates_call_cut(&invalid, std::slice::from_ref(&budget)));
        invalid = cut.clone();
        invalid.selected_infections = 0;
        assert!(!validates_call_cut(&invalid, std::slice::from_ref(&budget)));
        assert_eq!(
            judge_call_cut(&invalid, std::slice::from_ref(&budget), false),
            Some(CallCutJudgment::Unjudged(
                UnjudgedCallCutReason::UninfectedExecution
            ))
        );
        assert_eq!(
            judge_call_cut(&cut, std::slice::from_ref(&budget), true),
            Some(CallCutJudgment::Unjudged(
                UnjudgedCallCutReason::ClockedExecution
            ))
        );
        invalid = cut.clone();
        invalid.evaluations += 1;
        assert!(!validates_call_cut(&invalid, std::slice::from_ref(&budget)));
        assert!(!validates_call_cut(&cut, &[budget.clone(), budget]));
    }

    #[test]
    fn only_the_declared_route_opts_in_and_an_active_budget_cannot_be_reset() {
        let mut switch = MutationSwitch::new(Some(SITE.into()));
        switch.declare("other");
        let budget = CallBudget {
            key: key("one"),
            active_site: "wrong".into(),
            limit: 2,
            baseline: CallBudgetBaseline::Stable,
        };
        assert!(switch.enable_call_budget(key("one"), Some(budget)).is_err());
        switch.enable_call_budget(key("one"), None).unwrap();
        assert!(
            switch
                .evidence(observations(key("one"), true))
                .bounded_calls
        );
        assert!(
            !switch
                .evidence(observations(key("two"), true))
                .bounded_calls
        );
        assert!(switch.enable_call_budget(key("one"), None).is_err());

        let mut late = MutationSwitch::default();
        late.choose(SITE, true, false);
        assert!(late.enable_call_budget(key("one"), None).is_err());
    }
}
