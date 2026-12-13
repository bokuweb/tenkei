use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::evidence::ObservationRoute;

use super::{RuntimeEvidence, classification::valid_site};

const WORK_FLOOR: u128 = 100_000;
const OWNER_WORK_MULTIPLIER: u128 = 10;

/// Completed comparison calls in one reproducible, clock-independent route.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeRouteWork {
    pub key: ObservationRoute,
    pub calls: u64,
}

/// Find completed active work on routes with matching clean observations and counts.
///
/// The caller supplies observations from a completed execution whose process
/// outcome permits attribution. Opting in declares clock independence.
pub fn runtime_route_work(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    mutant: &BTreeMap<ObservationRoute, RuntimeEvidence>,
) -> Vec<RuntimeRouteWork> {
    if !valid_site(site) {
        return Vec::new();
    }
    mutant
        .iter()
        .filter_map(|(key, active)| {
            let first = first.get(key)?;
            let repeat = repeat.get(key)?;
            let clean_calls = route_calls(key, first, None)?;
            if first.observation != repeat.observation
                || route_calls(key, repeat, None)? != clean_calls
            {
                return None;
            }
            let calls = route_calls(key, active, Some(site))?;
            (calls != 0).then(|| RuntimeRouteWork {
                key: key.clone(),
                calls,
            })
        })
        .collect()
}

fn route_calls(key: &ObservationRoute, row: &RuntimeEvidence, active: Option<&str>) -> Option<u64> {
    if row.bounded_calls
        && !row.clocked
        && row.active.as_deref() == active
        && row.observation.key() == key
        && row.is_valid()
    {
        row.evaluation_count()
    } else {
        None
    }
}

/// The cumulative call budget for one mutation across its ordered owners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AggregateWork {
    limit: u128,
    counted: u128,
}

impl AggregateWork {
    /// Derive the limit from the maximum clean test count in each owner file.
    pub fn from_owner_maxima(owner_maxima: impl IntoIterator<Item = u128>) -> Self {
        let clean = owner_maxima.into_iter().fold(0u128, u128::saturating_add);
        Self {
            limit: clean.saturating_mul(OWNER_WORK_MULTIPLIER).max(WORK_FLOOR),
            counted: 0,
        }
    }

    pub fn limit(&self) -> u128 {
        self.limit
    }

    pub fn counted(&self) -> u128 {
        self.counted
    }

    /// Charge an owner's completed calls and report only the first crossing.
    ///
    /// Equality is within the budget. Once crossed, the count is frozen at
    /// the crossing owner so later calls cannot change the reported evidence.
    pub fn charge(&mut self, calls: u128) -> bool {
        if self.counted > self.limit {
            return false;
        }
        self.counted = self.counted.saturating_add(calls);
        self.counted > self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{evidence::ObservationEvidence, mutation::SiteCount, registry::HistoryRoute};

    const SITE: &str = "selected";

    fn key(history: &str) -> ObservationRoute {
        ObservationRoute {
            law: "test.law".into(),
            test: "test::route".into(),
            route: HistoryRoute::FixedHistory { id: history.into() },
        }
    }

    fn row(history: &str, active: Option<&str>, calls: u64) -> RuntimeEvidence {
        RuntimeEvidence {
            observation: ObservationEvidence::new(key(history), &[true.into()]).unwrap(),
            active: active.map(str::to_owned),
            sites: BTreeMap::from([(
                SITE.into(),
                SiteCount {
                    evaluations: calls,
                    ..SiteCount::default()
                },
            )]),
            work: None,
            bounded_calls: true,
            progress_tracking: false,
            clocked: false,
        }
    }

    #[test]
    fn budget_uses_the_floor_and_counts_the_first_strict_crossing() {
        let mut work = AggregateWork::from_owner_maxima([0, 1]);
        assert_eq!(work.limit(), 100_000);
        assert!(!work.charge(40_000));
        assert!(!work.charge(60_000));
        assert_eq!(work.counted(), 100_000);
        assert!(work.charge(1));
        assert!(!work.charge(10_000));
        assert_eq!(work.counted(), 100_001);
        assert_eq!(
            AggregateWork::from_owner_maxima([10_000, 1005]).limit(),
            110_050
        );
    }

    #[test]
    fn budget_does_not_wrap_when_calibration_or_charging_overflows() {
        let mut work = AggregateWork::from_owner_maxima([u128::MAX, 1]);
        assert_eq!(work.limit(), u128::MAX);
        assert!(!work.charge(u128::MAX));
        assert!(!work.charge(1));
        assert_eq!(work.counted(), u128::MAX);

        let mut work = AggregateWork::from_owner_maxima([0]);
        assert!(!work.charge(1));
        assert!(work.charge(u128::MAX));
        assert_eq!(work.counted(), u128::MAX);
    }

    #[test]
    fn counts_active_work_on_the_exact_stable_route() {
        let first = BTreeMap::from([(key("history"), row("history", None, 6))]);
        let mut repeat = first.clone();
        repeat.get_mut(&key("history")).unwrap().sites = BTreeMap::from([(
            "other".into(),
            SiteCount {
                evaluations: 6,
                ..SiteCount::default()
            },
        )]);
        let mut active = row("history", Some(SITE), 11);
        active.observation = ObservationEvidence::new(key("history"), &[false.into()]).unwrap();
        let mutant = BTreeMap::from([(key("history"), active)]);
        assert_eq!(
            runtime_route_work(SITE, &first, &repeat, &mutant),
            [RuntimeRouteWork {
                key: key("history"),
                calls: 11
            }],
        );
    }

    #[test]
    fn ignores_clocked_routes_in_either_clean_run_or_the_mutant() {
        let key = key("history");
        let clean = BTreeMap::from([(key.clone(), row("history", None, 6))]);
        let active = BTreeMap::from([(key.clone(), row("history", Some(SITE), 11))]);
        for clocked_run in 0..3 {
            let mut rows = [clean.clone(), clean.clone(), active.clone()];
            rows[clocked_run].get_mut(&key).unwrap().clocked = true;
            let [first, repeat, mutant] = rows;
            assert!(runtime_route_work(SITE, &first, &repeat, &mutant).is_empty());
        }
    }

    #[test]
    fn ignores_unstable_clean_counts_observations_and_opt_in() {
        let first = BTreeMap::from([(key("history"), row("history", None, 6))]);
        let mutant = BTreeMap::from([(key("history"), row("history", Some(SITE), 11))]);
        let mut changed_observation = row("history", None, 6);
        changed_observation.observation =
            ObservationEvidence::new(key("history"), &[false.into()]).unwrap();
        let mut unbounded = row("history", None, 6);
        unbounded.bounded_calls = false;
        for repeat in [
            row("history", None, 7),
            changed_observation,
            unbounded,
            row("history", Some(SITE), 6),
            row("wrong-history", None, 6),
        ] {
            let repeat = BTreeMap::from([(key("history"), repeat)]);
            assert!(runtime_route_work(SITE, &first, &repeat, &mutant).is_empty());
        }
        assert!(runtime_route_work(SITE, &first, &BTreeMap::new(), &mutant).is_empty());
    }

    #[test]
    fn ignores_invalid_unopted_misattributed_zero_and_overflowing_active_rows() {
        let clean = BTreeMap::from([(key("history"), row("history", None, 6))]);
        let mut invalid = row("history", Some(SITE), 3);
        invalid.sites.get_mut(SITE).unwrap().original_true = 4;
        let mut unbounded = row("history", Some(SITE), 11);
        unbounded.bounded_calls = false;
        let mut overflowing = row("history", Some(SITE), u64::MAX);
        overflowing.sites.insert(
            "other".into(),
            SiteCount {
                evaluations: 1,
                ..SiteCount::default()
            },
        );
        for active in [
            invalid,
            unbounded,
            overflowing,
            row("history", Some("another-site"), 11),
            row("wrong-history", Some(SITE), 11),
            row("history", Some(SITE), 0),
        ] {
            let mutant = BTreeMap::from([(key("history"), active)]);
            assert!(runtime_route_work(SITE, &clean, &clean, &mutant).is_empty());
        }
    }
}
