use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::evidence::ObservationRoute;

use super::{RuntimeEvidence, call_budget::valid_route, classification::valid_site};

pub const PROGRESS_PLAN_ENV: &str = "TENKEI_ORACLE_PROGRESS_PLAN_FILE";
pub const PROGRESS_CUT_ENV: &str = "TENKEI_ORACLE_PROGRESS_CUT_FILE";
pub const PROGRESS_CUT_EXIT_CODE: u8 = 88;
pub const NO_PROGRESS_IDLE_MS: u64 = 500;

/// Reproducible routes that may report exhaustion of owned asynchronous work.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressPlan {
    pub active_site: String,
    pub horizon_ms: u64,
    pub routes: Vec<ObservationRoute>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressCut {
    pub key: ObservationRoute,
    pub active_site: String,
    pub idle_ms: u64,
    pub selected_infections: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessProgressCut {
    pub pid: u32,
    pub cut: ProgressCut,
}

/// Select opted-in routes with agreeing clean observations and an eligible site.
///
/// A route may use a real clock or I/O. Its call counts need not agree because
/// this authorization depends on liveness observations, not a count threshold.
pub fn progress_routes(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
) -> Vec<ObservationRoute> {
    if !valid_site(site) {
        return Vec::new();
    }
    let eligible = |key: &ObservationRoute, row: &RuntimeEvidence| {
        row.progress_tracking
            && row.active.is_none()
            && row.is_valid()
            && row.observation.key() == key
            && row
                .sites
                .get(site)
                .is_some_and(|count| count.infections > 0)
    };
    first
        .iter()
        .filter_map(|(key, clean)| {
            let again = repeat.get(key)?;
            (eligible(key, clean) && eligible(key, again) && clean.observation == again.observation)
                .then(|| key.clone())
        })
        .collect()
}

/// Verify that the observed lack of progress belongs to a granted route.
pub fn validates_progress_cut(cut: &ProgressCut, plan: &ProgressPlan) -> bool {
    valid_site(&plan.active_site)
        && cut.active_site == plan.active_site
        && valid_route(&cut.key)
        && (NO_PROGRESS_IDLE_MS..=plan.horizon_ms).contains(&cut.idle_ms)
        && cut.selected_infections > 0
        && plan.routes.iter().filter(|key| **key == cut.key).count() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{evidence::ObservationEvidence, mutation::MutationSwitch, registry::HistoryRoute};

    fn route(name: &str) -> ObservationRoute {
        ObservationRoute {
            law: "todo.completes".into(),
            test: "completes".into(),
            route: HistoryRoute::Constructed { name: name.into() },
        }
    }

    fn clean(key: &ObservationRoute, value: bool, calls: usize) -> RuntimeEvidence {
        let mut switch = MutationSwitch::new(None);
        switch.enable_progress_tracking(key.clone()).unwrap();
        for _ in 0..calls {
            switch.choose("site", true, false);
        }
        switch.evidence(ObservationEvidence::new(key.clone(), &[serde_json::json!(value)]).unwrap())
    }

    #[test]
    fn tracking_starts_before_any_comparisons_and_marks_only_its_route() {
        let key = route("tracked");
        let mut reused = MutationSwitch::new(None);
        reused.choose("site", false, true);
        assert!(reused.enable_progress_tracking(key.clone()).is_err());
        let mut fresh = MutationSwitch::new(None);
        fresh.declare("site");
        fresh.enable_progress_tracking(key.clone()).unwrap();
        assert!(fresh.enable_progress_tracking(key).is_err());
        let other = ObservationEvidence::new(route("other"), &[serde_json::json!(true)]).unwrap();
        assert!(!fresh.evidence(other).progress_tracking);
    }

    #[test]
    fn eligibility_does_not_require_matching_call_counts_or_a_clock_free_route() {
        let key = route("stable");
        let mut clean_once = clean(&key, true, 1);
        let mut clean_twice = clean(&key, true, 2);
        clean_once.clocked = true;
        clean_twice.clocked = true;
        let mut first = BTreeMap::from([(key.clone(), clean_once)]);
        let repeat = BTreeMap::from([(key.clone(), clean_twice)]);
        assert_eq!(
            progress_routes("site", &first, &repeat),
            std::slice::from_ref(&key)
        );
        first.get_mut(&key).unwrap().progress_tracking = false;
        assert!(progress_routes("site", &first, &repeat).is_empty());
        first.insert(key.clone(), clean(&key, false, 1));
        assert!(progress_routes("site", &first, &repeat).is_empty());
        first.insert(key.clone(), clean(&key, true, 0));
        assert!(progress_routes("site", &first, &repeat).is_empty());
    }

    #[test]
    fn validates_route_active_site_and_idle_horizon() {
        let key = route("stable");
        let mut plan = ProgressPlan {
            active_site: "site".into(),
            horizon_ms: 1200,
            routes: vec![key.clone()],
        };
        let mut cut = ProgressCut {
            key: key.clone(),
            active_site: "site".into(),
            idle_ms: 500,
            selected_infections: 1,
        };
        assert!(validates_progress_cut(&cut, &plan));
        cut.idle_ms = 499;
        assert!(!validates_progress_cut(&cut, &plan));
        cut.idle_ms = 1201;
        assert!(!validates_progress_cut(&cut, &plan));
        cut.idle_ms = 500;
        cut.key = route("another");
        assert!(!validates_progress_cut(&cut, &plan));
        cut.key = key.clone();
        cut.selected_infections = 0;
        assert!(!validates_progress_cut(&cut, &plan));
        cut.selected_infections = 1;
        plan.routes.push(key);
        assert!(!validates_progress_cut(&cut, &plan));
    }
}
