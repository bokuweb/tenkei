use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex, OnceLock},
};

use serde::{Deserialize, Serialize};

use crate::evidence::ObservationRoute;

use super::{RuntimeEvidence, classification::valid_site};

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

/// A live comparison limit shared by the routes of one test execution.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestCallBudget {
    pub law: String,
    pub test: String,
    pub active_site: String,
    pub limit: u64,
    #[serde(default, skip_serializing_if = "CallBudgetBaseline::is_stable")]
    pub baseline: CallBudgetBaseline,
}

impl TestCallBudget {
    fn is_valid(&self) -> bool {
        !self.law.trim().is_empty()
            && !self.test.trim().is_empty()
            && valid_site(&self.active_site)
            && self.limit < u64::MAX
    }

    fn owns(&self, key: &ObservationRoute) -> bool {
        self.law == key.law && self.test == key.test && valid_route(key)
    }
}

/// The runtime runner grants either individual route limits or one test limit.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CallPlan {
    Route(Vec<CallBudget>),
    Test(TestCallBudget),
}

impl Default for CallPlan {
    fn default() -> Self {
        Self::Route(Vec::new())
    }
}

impl CallPlan {
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Route(budgets) if budgets.is_empty())
    }

    pub fn judge_cut(&self, cut: &CallCut, clocked_execution: bool) -> Option<CallCutJudgment> {
        match self {
            Self::Route(budgets) => judge_call_cut(cut, budgets, clocked_execution),
            Self::Test(budget) => judge_test_call_cut(cut, budget, clocked_execution),
        }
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

/// Calibrate a named test from its ordered clean captures and its file's clean maximum.
pub fn test_call_budget(
    law: &str,
    test: &str,
    site: &str,
    first: &[&RuntimeEvidence],
    repeat: &[&RuntimeEvidence],
    file_maximum: u128,
) -> Option<TestCallBudget> {
    let budget = TestCallBudget {
        law: law.into(),
        test: test.into(),
        active_site: site.into(),
        limit: call_limit(file_maximum)?,
        baseline: test_call_baseline(first, repeat),
    };
    let rows = first.iter().chain(repeat).copied();
    if !budget.is_valid()
        || !rows
            .clone()
            .all(|row| row.active.is_none() && row.is_valid() && budget.owns(row.observation.key()))
        || !rows.clone().any(|row| {
            row.bounded_calls
                && row
                    .sites
                    .get(site)
                    .is_some_and(|count| count.infections > 0)
        })
    {
        return None;
    }

    Some(budget)
}

/// Classify the stability of a test's ordered observations and total clean work.
pub fn test_call_baseline(
    first: &[&RuntimeEvidence],
    repeat: &[&RuntimeEvidence],
) -> CallBudgetBaseline {
    let total = |rows: &[&RuntimeEvidence]| {
        rows.iter()
            .flat_map(|row| row.sites.values())
            .map(|count| u128::from(count.evaluations))
            .sum::<u128>()
    };
    let rows = first.iter().chain(repeat).copied();
    if rows.clone().any(|row| row.clocked) {
        CallBudgetBaseline::Clocked
    } else if rows.clone().any(|row| !row.bounded_calls)
        || first.len() != repeat.len()
        || !first
            .iter()
            .zip(repeat)
            .all(|(a, b)| a.observation == b.observation)
        || total(first) != total(repeat)
    {
        CallBudgetBaseline::Unstable
    } else {
        CallBudgetBaseline::Stable
    }
}

fn call_limit(calls: u128) -> Option<u64> {
    let scaled = calls
        .checked_mul(u128::from(CLEAN_CALL_MULTIPLIER))?
        .max(u128::from(CALL_FLOOR));
    let limit = u64::try_from(scaled).ok()?;
    limit.checked_add(1)?;
    Some(limit)
}

/// Derive limits from the maximum clean work of each explicitly bounded route.
pub fn call_budgets(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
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

            let calls = rows
                .clone()
                .try_fold(0, |largest, row| Some(largest.max(row.evaluation_count()?)))?;
            let limit = call_limit(u128::from(calls))?;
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
    UnboundedExecution,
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
    if matches.next().is_some() || !budget.is_valid() {
        return None;
    }
    judge_limit(cut, budget.limit, budget.baseline, clocked_execution)
}

/// Check a cutoff on any reproducible route owned by the granted test.
pub fn judge_test_call_cut(
    cut: &CallCut,
    budget: &TestCallBudget,
    clocked_execution: bool,
) -> Option<CallCutJudgment> {
    if !budget.is_valid() || !budget.owns(&cut.key) || budget.active_site != cut.active_site {
        return None;
    }
    judge_limit(cut, budget.limit, budget.baseline, clocked_execution)
}

fn judge_limit(
    cut: &CallCut,
    limit: u64,
    baseline: CallBudgetBaseline,
    clocked_execution: bool,
) -> Option<CallCutJudgment> {
    if limit != cut.limit || cut.evaluations != limit + 1 || cut.selected_infections > limit {
        return None;
    }
    let reason = match baseline {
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

#[derive(Default)]
struct ComparisonCounts {
    completed: u64,
    selected_infections: u64,
    clocked: bool,
}

struct ComparisonCharge {
    calls: u64,
    selected_infections: u64,
    clocked: bool,
    blocked_after: bool,
}

struct MeterCut {
    receipt: Box<CallCut>,
    clocked: bool,
}

impl ComparisonCounts {
    fn advance(
        &mut self,
        key: &ObservationRoute,
        limit: u64,
        active_site: &str,
        charge: ComparisonCharge,
    ) -> Option<MeterCut> {
        self.clocked |= charge.clocked;
        let remaining = limit - self.completed;
        if charge.calls < remaining || (charge.calls == remaining && !charge.blocked_after) {
            self.completed += charge.calls;
            self.selected_infections += charge.selected_infections;
            return None;
        }
        let discarded = charge.calls - remaining;
        // Completed batches have no event order, so excess work may contain every infection.
        let accepted_infections = charge.selected_infections.saturating_sub(discarded);
        Some(MeterCut {
            receipt: Box::new(CallCut {
                key: key.clone(),
                active_site: active_site.to_owned(),
                limit,
                evaluations: limit + 1,
                selected_infections: self.selected_infections + accepted_infections,
            }),
            clocked: self.clocked,
        })
    }

    fn adopt_descendant_cutoff(
        &mut self,
        cut: &CallCut,
        previous_calls: u64,
        previous_infections: u64,
    ) -> io::Result<MeterCut> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "descendant prefix was not charged",
            )
        };
        if self.completed < previous_calls
            || self.selected_infections < previous_infections
            || self.completed - self.selected_infections < previous_calls - previous_infections
        {
            return Err(invalid());
        }

        // The descendant attempted one more comparison after its last completed count.
        Ok(self
            .advance(
                &cut.key,
                cut.limit,
                &cut.active_site,
                ComparisonCharge {
                    calls: cut.limit - previous_calls,
                    selected_infections: cut.selected_infections - previous_infections,
                    clocked: true,
                    blocked_after: true,
                },
            )
            .expect("verified descendant cutoff reaches the shared limit"))
    }
}

struct SharedTestCalls {
    grant: TestCallBudget,
    counts: Mutex<ComparisonCounts>,
    cut: OnceLock<MeterCut>,
}

/// Shares the limit and first-cut receipt across all switches of one test run.
#[derive(Clone)]
pub struct TestCallMeter(Arc<SharedTestCalls>);

impl TestCallMeter {
    pub fn new(grant: TestCallBudget) -> io::Result<Self> {
        if !grant.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid test call budget",
            ));
        }
        Ok(Self(Arc::new(SharedTestCalls {
            grant,
            counts: Mutex::default(),
            cut: OnceLock::new(),
        })))
    }

    pub(super) fn matches(&self, key: &ObservationRoute, active: Option<&str>) -> bool {
        self.0.grant.owns(key) && Some(self.0.grant.active_site.as_str()) == active
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn grant(&self) -> &TestCallBudget {
        &self.0.grant
    }

    fn adopt_descendant_cutoff(
        &self,
        cut: &CallCut,
        previous_calls: u64,
        previous_infections: u64,
    ) -> io::Result<Box<CallCut>> {
        let mut counts = self.0.counts.lock().expect("test call meter was poisoned");
        if let Some(cut) = self.0.cut.get() {
            return Ok(cut.receipt.clone());
        }
        let blocked = counts.adopt_descendant_cutoff(cut, previous_calls, previous_infections)?;
        Ok(self.0.cut.get_or_init(|| blocked).receipt.clone())
    }

    fn charge(&self, key: &ObservationRoute, charge: ComparisonCharge) -> Result<(), Box<CallCut>> {
        let mut counts = self.0.counts.lock().expect("test call meter was poisoned");
        if let Some(cut) = self.0.cut.get() {
            return Err(cut.receipt.clone());
        }
        let grant = &self.0.grant;
        if let Some(cut) = counts.advance(key, grant.limit, &grant.active_site, charge) {
            let cut = self.0.cut.get_or_init(|| cut);
            return Err(cut.receipt.clone());
        }
        Ok(())
    }
}

enum MeterScope {
    Unbounded,
    Route {
        budget: CallBudget,
        counts: ComparisonCounts,
        cut: Option<MeterCut>,
    },
    Test(TestCallMeter),
}

pub(super) struct CallMeter {
    pub(super) key: ObservationRoute,
    scope: MeterScope,
}

impl CallMeter {
    pub(super) fn new(key: ObservationRoute, budget: Option<CallBudget>) -> Self {
        let scope = match budget {
            Some(budget) => MeterScope::Route {
                budget,
                counts: ComparisonCounts::default(),
                cut: None,
            },
            None => MeterScope::Unbounded,
        };
        Self { key, scope }
    }

    pub(super) fn for_test(key: ObservationRoute, meter: &TestCallMeter) -> Self {
        Self {
            key,
            scope: MeterScope::Test(meter.clone()),
        }
    }

    pub(super) fn cut(&self) -> Option<&CallCut> {
        self.meter_cut().map(|cut| cut.receipt.as_ref())
    }

    pub(super) fn cut_clocked(&self) -> bool {
        self.meter_cut().is_some_and(|cut| cut.clocked)
    }

    fn meter_cut(&self) -> Option<&MeterCut> {
        match &self.scope {
            MeterScope::Unbounded => None,
            MeterScope::Route { cut, .. } => cut.as_ref(),
            MeterScope::Test(meter) => meter.0.cut.get(),
        }
    }

    pub(super) fn before_call(&mut self, selected_infected: bool) -> Result<(), Box<CallCut>> {
        self.charge(ComparisonCharge {
            calls: 1,
            selected_infections: u64::from(selected_infected),
            clocked: false,
            blocked_after: false,
        })
    }

    pub(super) fn merge_descendant_counts(
        &mut self,
        calls: u64,
        selected_infections: u64,
    ) -> Result<(), Box<CallCut>> {
        self.charge(ComparisonCharge {
            calls,
            selected_infections,
            clocked: true,
            blocked_after: false,
        })
    }

    pub(super) fn adopt_descendant_cutoff(
        &mut self,
        receipt: &CallCut,
        previous_calls: u64,
        previous_infections: u64,
    ) -> io::Result<Box<CallCut>> {
        let authorized = receipt.key == self.key
            && match &self.scope {
                MeterScope::Unbounded => false,
                MeterScope::Route { budget, .. } => {
                    judge_call_cut(receipt, std::slice::from_ref(budget), true).is_some()
                }
                MeterScope::Test(meter) => {
                    judge_test_call_cut(receipt, &meter.0.grant, true).is_some()
                }
            };
        if !authorized {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "descendant cutoff does not match the parent budget",
            ));
        }
        match &mut self.scope {
            MeterScope::Unbounded => unreachable!("authorized descendant cutoff has a meter"),
            MeterScope::Route { counts, cut, .. } => {
                if let Some(cut) = cut {
                    return Ok(cut.receipt.clone());
                }
                let blocked =
                    counts.adopt_descendant_cutoff(receipt, previous_calls, previous_infections)?;
                let result = blocked.receipt.clone();
                *cut = Some(blocked);
                Ok(result)
            }
            MeterScope::Test(meter) => {
                meter.adopt_descendant_cutoff(receipt, previous_calls, previous_infections)
            }
        }
    }

    fn charge(&mut self, charge: ComparisonCharge) -> Result<(), Box<CallCut>> {
        match &mut self.scope {
            MeterScope::Unbounded => Ok(()),
            MeterScope::Route {
                budget,
                counts,
                cut,
            } => {
                if let Some(cut) = cut {
                    return Err(cut.receipt.clone());
                }
                if let Some(blocked) =
                    counts.advance(&self.key, budget.limit, &budget.active_site, charge)
                {
                    let receipt = blocked.receipt.clone();
                    *cut = Some(blocked);
                    return Err(receipt);
                }
                Ok(())
            }
            MeterScope::Test(meter) => meter.charge(&self.key, charge),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evidence::ObservationEvidence,
        mutation::{Comparison, MutationSwitch, SiteCount},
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
    fn a_test_limit_counts_across_routes_and_keeps_the_first_receipt() {
        let grant = TestCallBudget {
            law: key("first").law,
            test: key("first").test,
            active_site: SITE.into(),
            limit: 3,
            baseline: CallBudgetBaseline::Stable,
        };
        let meter = TestCallMeter::new(grant.clone()).unwrap();
        let independent = TestCallMeter::new(grant.clone()).unwrap();
        let mut first = MutationSwitch::new(Some(SITE.into()));
        let mut second = MutationSwitch::new(Some(SITE.into()));
        first.enable_test_call_budget(key("first"), &meter).unwrap();
        second
            .enable_test_call_budget(key("second"), &meter)
            .unwrap();
        assert!(!first.try_choose(SITE, true, false).unwrap());
        assert!(first.try_choose("other", true, true).unwrap());
        assert!(second.try_choose("other", true, true).unwrap());

        let cut = second.try_choose("other", true, true).unwrap_err();
        assert_eq!(
            *cut,
            CallCut {
                key: key("second"),
                active_site: SITE.into(),
                limit: 3,
                evaluations: 4,
                selected_infections: 1,
            }
        );
        assert_eq!(
            judge_test_call_cut(&cut, &grant, false),
            Some(CallCutJudgment::Caught)
        );
        assert_eq!(first.call_cut(), Some(cut.as_ref()));
        assert_eq!(first.try_choose(SITE, false, true), Err(cut));
        assert_eq!(first.count(SITE).unwrap().evaluations, 1);
        assert_eq!(second.count("other").unwrap().evaluations, 1);
        assert!(second.count(SITE).is_none());

        let mut another = MutationSwitch::new(Some(SITE.into()));
        let different_test = ObservationRoute {
            test: "other".into(),
            ..key("first")
        };
        assert!(
            another
                .enable_test_call_budget(different_test, &independent)
                .is_err()
        );
        another
            .enable_test_call_budget(key("first"), &independent)
            .unwrap();
        assert!(!another.try_choose(SITE, true, false).unwrap());
    }

    #[test]
    fn test_baseline_uses_all_routes_in_capture_order_and_total_work() {
        let mut first = clean(2);
        let mut second = clean(5);
        second.observation = observations(key("second"), false);
        second.sites.remove(SITE);
        let baseline = key("one");
        let calibrate = |left: &[&RuntimeEvidence], right: &[&RuntimeEvidence]| {
            test_call_budget(&baseline.law, &baseline.test, SITE, left, right, 1200).unwrap()
        };
        let captures = [&first, &second];
        let grant = calibrate(&captures, &captures);
        assert_eq!(grant.limit, 120_000);
        assert_eq!(grant.baseline, CallBudgetBaseline::Stable);
        assert_eq!(
            calibrate(&captures, &[&second, &first]).baseline,
            CallBudgetBaseline::Unstable
        );

        let mut redistributed = first.clone();
        let mut less = second.clone();
        redistributed.sites.get_mut("other").unwrap().evaluations += 1;
        less.sites.get_mut("other").unwrap().evaluations -= 1;
        assert_eq!(
            calibrate(&captures, &[&redistributed, &less]).baseline,
            CallBudgetBaseline::Stable
        );
        assert_eq!(
            calibrate(&captures, &[&first, &less]).baseline,
            CallBudgetBaseline::Unstable
        );
        first.clocked = true;
        let clocked = calibrate(&[&first, &second], &[&second, &first]);
        assert_eq!(clocked.baseline, CallBudgetBaseline::Clocked);
        let roundtrip: CallPlan =
            serde_json::from_str(&serde_json::to_string(&CallPlan::Test(clocked.clone())).unwrap())
                .unwrap();
        assert_eq!(roundtrip, CallPlan::Test(clocked));
        assert_eq!(
            serde_json::from_str::<CallPlan>("[]").unwrap(),
            CallPlan::default()
        );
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
    fn test_limit_rejects_unrepresentable_file_maxima() {
        let row = clean(1);
        let rows = [&row];
        let owner = key("one");
        let calculate =
            |maximum| test_call_budget(&owner.law, &owner.test, SITE, &rows, &rows, maximum);
        let largest = u64::MAX / CLEAN_CALL_MULTIPLIER;
        let maximum = u128::from(largest);
        let budget = calculate(maximum).unwrap();
        assert_eq!(budget.limit, largest * CLEAN_CALL_MULTIPLIER);
        assert!(budget.limit.checked_add(1).is_some());
        assert!(calculate(maximum + 1).is_none());
        assert!(calculate(u128::MAX).is_none());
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
