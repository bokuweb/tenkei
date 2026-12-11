use std::collections::BTreeMap;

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

/// Derive limits from stable clean replays of explicitly bounded routes.
pub fn call_budgets(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
) -> Vec<CallBudget> {
    if !valid_site(site) {
        return Vec::new();
    }
    first
        .iter()
        .filter_map(|(key, clean)| {
            if !clean.bounded_calls
                || clean.clocked
                || clean.active.is_some()
                || !clean.is_valid()
                || clean.observation.key() != key
                || repeat.get(key) != Some(clean)
                || clean.sites.get(site)?.infections == 0
            {
                return None;
            }
            let limit = clean
                .evaluation_count()?
                .saturating_mul(CLEAN_CALL_MULTIPLIER)
                .max(CALL_FLOOR);
            (limit < u64::MAX).then(|| CallBudget {
                key: key.clone(),
                active_site: site.to_owned(),
                limit,
            })
        })
        .collect()
}

/// A receipt is a semantic cut only when it matches a granted limit and
/// shows that the selected mutation changed at least one completed call.
pub fn validates_call_cut(cut: &CallCut, budgets: &[CallBudget]) -> bool {
    if cut.selected_infections == 0 || cut.selected_infections > cut.limit {
        return false;
    }
    let mut matches = budgets
        .iter()
        .filter(|budget| budget.key == cut.key && budget.active_site == cut.active_site);
    let Some(budget) = matches.next() else {
        return false;
    };
    matches.next().is_none()
        && budget.is_valid()
        && budget.limit == cut.limit
        && cut.evaluations == budget.limit + 1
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
                }],
            );
        }
        let saturated = manifest(clean(u64::MAX));
        assert!(call_budgets(SITE, &saturated, &saturated).is_empty());
    }

    #[test]
    fn calibration_rejects_unstable_unbounded_misattributed_and_uninfected_baselines() {
        let record = clean(10);
        let baseline = manifest(record.clone());
        assert!(call_budgets(SITE, &baseline, &manifest(clean(11))).is_empty());
        assert!(call_budgets("other", &baseline, &baseline).is_empty());

        let mut changed = record.clone();
        changed.observation = observations(key("one"), false);
        assert!(call_budgets(SITE, &baseline, &manifest(changed)).is_empty());
        let mut ordinary = record.clone();
        ordinary.bounded_calls = false;
        let ordinary = manifest(ordinary);
        assert!(call_budgets(SITE, &ordinary, &ordinary).is_empty());
        let aliased = BTreeMap::from([(key("two"), record)]);
        assert!(call_budgets(SITE, &aliased, &aliased).is_empty());
    }

    #[test]
    fn either_clocked_clean_route_disqualifies_the_live_budget() {
        let clean = clean(10);
        let stable = manifest(clean.clone());
        let clocked = manifest(RuntimeEvidence {
            clocked: true,
            ..clean
        });
        assert!(call_budgets(SITE, &stable, &clocked).is_empty());
        assert!(call_budgets(SITE, &clocked, &stable).is_empty());
        assert!(call_budgets(SITE, &clocked, &clocked).is_empty());
    }

    #[test]
    fn first_call_above_the_limit_is_sticky_and_does_not_change_counts() {
        let key = key("one");
        let budget = CallBudget {
            key: key.clone(),
            active_site: SITE.into(),
            limit: CALL_FLOOR,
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
