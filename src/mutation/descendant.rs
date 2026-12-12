use std::{collections::BTreeMap, fmt, io};

use serde::{Deserialize, Serialize};

use super::{
    CallCut, MutationSwitch, SiteCount,
    classification::{deserialize_sites, valid_site, valid_sites},
};

/// A completed descendant's site counts for one mutation selection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DescendantCounts {
    #[serde(deserialize_with = "Option::deserialize")]
    pub active: Option<String>,
    #[serde(deserialize_with = "deserialize_sites")]
    pub sites: BTreeMap<String, SiteCount>,
}

#[derive(Debug)]
pub enum DescendantMergeError {
    Invalid(io::Error),
    CallCut(Box<CallCut>),
}

impl fmt::Display for DescendantMergeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => error.fmt(formatter),
            Self::CallCut(cut) => {
                write!(
                    formatter,
                    "call budget exceeded at {} evaluations",
                    cut.evaluations
                )
            }
        }
    }
}

impl std::error::Error for DescendantMergeError {}

fn invalid(message: &'static str) -> DescendantMergeError {
    DescendantMergeError::Invalid(io::Error::new(io::ErrorKind::InvalidData, message))
}

fn evaluation_count(sites: &BTreeMap<String, SiteCount>) -> Option<u64> {
    sites
        .values()
        .try_fold(0u64, |total, count| total.checked_add(count.evaluations))
}

enum TerminalCounts {
    Complete,
    ForwardedPrefix,
}

impl TerminalCounts {
    fn matches(&self, snapshot: &DescendantCounts, cut: &CallCut) -> bool {
        let Some(calls) = evaluation_count(&snapshot.sites) else {
            return false;
        };
        let infections = snapshot.selected_infections(&cut.active_site);
        match self {
            Self::Complete => calls == cut.limit && infections == cut.selected_infections,
            Self::ForwardedPrefix => {
                calls <= cut.limit
                    && infections <= cut.selected_infections
                    && cut
                        .limit
                        .checked_sub(cut.selected_infections)
                        .is_some_and(|non_infections| calls - infections <= non_infections)
            }
        }
    }
}

impl DescendantCounts {
    fn selected_infections(&self, site: &str) -> u64 {
        self.sites.get(site).map_or(0, |count| count.infections)
    }

    fn since(mut self, previous: &Self) -> Result<Self, DescendantMergeError> {
        if self.active != previous.active || !self.active.as_deref().is_none_or(valid_site) {
            return Err(invalid(
                "descendant snapshots must use the same active mutation",
            ));
        }
        if !valid_sites(&self.sites) || !valid_sites(&previous.sites) {
            return Err(invalid("invalid descendant site counts"));
        }
        evaluation_count(&self.sites).ok_or_else(|| invalid("descendant counts overflow"))?;

        for (site, previous) in &previous.sites {
            let current = self
                .sites
                .get_mut(site)
                .ok_or_else(|| invalid("descendant snapshot removed a site"))?;
            let decreased = || invalid("descendant snapshot counts decreased");
            *current = SiteCount {
                evaluations: current
                    .evaluations
                    .checked_sub(previous.evaluations)
                    .ok_or_else(decreased)?,
                infections: current
                    .infections
                    .checked_sub(previous.infections)
                    .ok_or_else(decreased)?,
                original_true: current
                    .original_true
                    .checked_sub(previous.original_true)
                    .ok_or_else(decreased)?,
            };
        }
        Ok(self)
    }
}

impl MutationSwitch {
    /// Charge the work added since the previous snapshot of this descendant.
    pub fn try_merge_descendant_snapshot(
        &mut self,
        current: DescendantCounts,
        previous: Option<&DescendantCounts>,
    ) -> Result<(), DescendantMergeError> {
        if let Some(cut) = self.call_cut() {
            return Err(DescendantMergeError::CallCut(Box::new(cut.clone())));
        }
        let delta = match previous {
            Some(previous) => current.since(previous)?,
            None => current,
        };
        self.try_merge_descendant_counts(delta)
    }

    /// Validate the next cumulative descendant snapshot without changing the meter.
    pub fn validate_descendant_snapshot(
        &self,
        current: DescendantCounts,
        previous: Option<&DescendantCounts>,
    ) -> Result<(), DescendantMergeError> {
        if current.active != self.active || !current.active.as_deref().is_none_or(valid_site) {
            return Err(invalid("descendant counts must match the active mutation"));
        }
        let delta = match previous {
            Some(previous) => current.since(previous)?,
            None => current,
        };
        if !valid_sites(&delta.sites) {
            return Err(invalid("invalid descendant site counts"));
        }
        evaluation_count(&delta.sites).ok_or_else(|| invalid("descendant counts overflow"))?;
        Ok(())
    }

    /// Adopt a descendant cutoff after checking its completed counts and parent grant.
    pub fn try_merge_descendant_cutoff(
        &mut self,
        current: DescendantCounts,
        previous: Option<&DescendantCounts>,
        cut: &CallCut,
    ) -> Result<(), DescendantMergeError> {
        self.merge_terminal(current, previous, cut, TerminalCounts::Complete)
    }

    /// Adopt a cutoff forwarded by a descendant that already verified a deeper cutoff.
    /// Its site counts contain the visible prefix before the deeper work hit the limit.
    pub fn try_merge_forwarded_descendant_cutoff(
        &mut self,
        current: DescendantCounts,
        previous: Option<&DescendantCounts>,
        cut: &CallCut,
    ) -> Result<(), DescendantMergeError> {
        self.merge_terminal(current, previous, cut, TerminalCounts::ForwardedPrefix)
    }

    fn merge_terminal(
        &mut self,
        current: DescendantCounts,
        previous: Option<&DescendantCounts>,
        cut: &CallCut,
        terminal: TerminalCounts,
    ) -> Result<(), DescendantMergeError> {
        if let Some(cut) = self.call_cut() {
            return Err(DescendantMergeError::CallCut(Box::new(cut.clone())));
        }
        if self.active.as_deref() != Some(cut.active_site.as_str())
            || current.active != self.active
            || !valid_sites(&current.sites)
            || !terminal.matches(&current, cut)
        {
            return Err(invalid(
                "descendant cutoff does not match its completed counts",
            ));
        }

        let (previous_calls, previous_infections) = match previous {
            Some(previous) => {
                let delta = current.since(previous)?;
                if !valid_sites(&delta.sites) {
                    return Err(invalid("invalid descendant site count delta"));
                }
                (
                    evaluation_count(&previous.sites)
                        .ok_or_else(|| invalid("descendant counts overflow"))?,
                    previous.selected_infections(&cut.active_site),
                )
            }
            None => (0, 0),
        };
        let meter = self
            .meter
            .as_mut()
            .ok_or_else(|| invalid("no parent call budget for descendant cutoff"))?;
        let cutoff = meter
            .adopt_descendant_cutoff(cut, previous_calls, previous_infections)
            .map_err(DescendantMergeError::Invalid)?;
        Err(DescendantMergeError::CallCut(cutoff))
    }

    /// Snapshot the completed counts to pass to the descendant's owner.
    pub fn descendant_counts(&self) -> DescendantCounts {
        DescendantCounts {
            active: self.active.clone(),
            sites: self.counts.clone(),
        }
    }

    /// Charge one validated descendant batch and merge its completed site counts.
    pub fn try_merge_descendant_counts(
        &mut self,
        batch: DescendantCounts,
    ) -> Result<(), DescendantMergeError> {
        if let Some(cut) = self.call_cut() {
            return Err(DescendantMergeError::CallCut(Box::new(cut.clone())));
        }
        if batch.active != self.active || !batch.active.as_deref().is_none_or(valid_site) {
            return Err(invalid("descendant counts must match the active mutation"));
        }
        if !valid_sites(&batch.sites) {
            return Err(invalid("invalid descendant site counts"));
        }

        let overflow = || invalid("descendant counts overflow");
        let evaluations = evaluation_count(&batch.sites).ok_or_else(overflow)?;
        evaluation_count(&self.counts)
            .and_then(|total| total.checked_add(evaluations))
            .ok_or_else(overflow)?;
        let selected_infections = batch
            .active
            .as_deref()
            .and_then(|site| batch.sites.get(site))
            .map_or(0, |count| count.infections);
        let updated = batch
            .sites
            .into_iter()
            .map(|(site, count)| {
                let total = self.counts.get(&site).copied().unwrap_or_default();
                Some((site, total.checked_add(count)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(overflow)?;

        if let Some(meter) = &mut self.meter {
            meter
                .merge_descendant_counts(evaluations, selected_infections)
                .map_err(DescendantMergeError::CallCut)?;
        }
        self.counts.extend(updated);
        self.descendant_clocked = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evidence::{ObservationEvidence, ObservationRoute},
        mutation::{CallBudget, CallBudgetBaseline, TestCallBudget, TestCallMeter},
        registry::HistoryRoute,
    };
    use serde_json::json;

    const ACTIVE: &str = "todo.toggle";

    fn key(history: &str) -> ObservationRoute {
        ObservationRoute {
            law: "todo.toggle".into(),
            test: "descendant".into(),
            route: HistoryRoute::FixedHistory { id: history.into() },
        }
    }

    fn switch() -> MutationSwitch {
        MutationSwitch::new(Some(ACTIVE.into()))
    }

    fn site(evaluations: u64, infections: u64, original_true: u64) -> SiteCount {
        SiteCount {
            evaluations,
            infections,
            original_true,
        }
    }

    fn batch<const N: usize>(sites: [(&str, SiteCount); N]) -> DescendantCounts {
        DescendantCounts {
            active: Some(ACTIVE.into()),
            sites: sites
                .into_iter()
                .map(|(key, count)| (key.into(), count))
                .collect(),
        }
    }

    fn budget(key: ObservationRoute, limit: u64) -> CallBudget {
        CallBudget {
            key,
            active_site: ACTIVE.into(),
            limit,
            baseline: CallBudgetBaseline::Stable,
        }
    }

    fn child_cut() -> CallCut {
        CallCut {
            key: key("child"),
            active_site: ACTIVE.into(),
            limit: 3,
            evaluations: 4,
            selected_infections: 2,
        }
    }

    #[test]
    fn a_terminal_cut_preserves_all_completed_infections_when_no_work_preceded_it() {
        let cut = child_cut();
        let mut parent = switch();
        parent
            .enable_call_budget(cut.key.clone(), Some(budget(cut.key.clone(), cut.limit)))
            .unwrap();

        assert!(matches!(
            parent.try_merge_descendant_cutoff(batch([(ACTIVE, site(3, 2, 3))]), None, &cut),
            Err(DescendantMergeError::CallCut(actual)) if *actual == cut
        ));
        assert!(parent.call_cut_clocked());
        assert!(parent.descendant_counts().sites.is_empty());
        assert!(matches!(parent.try_choose(ACTIVE, true, false), Err(actual) if *actual == cut));
    }

    #[test]
    fn a_shared_meter_adopts_a_cut_using_only_the_new_descendant_counts() {
        let cut = child_cut();
        let meter = TestCallMeter::new(TestCallBudget {
            law: cut.key.law.clone(),
            test: cut.key.test.clone(),
            active_site: ACTIVE.into(),
            limit: cut.limit,
            baseline: CallBudgetBaseline::Stable,
        })
        .unwrap();
        let mut first = switch();
        first
            .enable_test_call_budget(key("earlier route"), &meter)
            .unwrap();
        first.choose("todo.id", true, false);

        let mut parent = switch();
        parent
            .enable_test_call_budget(cut.key.clone(), &meter)
            .unwrap();
        let previous = batch([(ACTIVE, site(1, 1, 1))]);
        parent
            .try_merge_descendant_counts(previous.clone())
            .unwrap();

        let result = parent.try_merge_descendant_cutoff(
            batch([(ACTIVE, site(3, 2, 3))]),
            Some(&previous),
            &cut,
        );
        assert!(matches!(result, Err(DescendantMergeError::CallCut(actual))
            if actual.evaluations == 4 && actual.selected_infections == 1));
        assert_eq!(parent.descendant_counts(), previous);
        assert!(parent.call_cut_clocked());
        assert_eq!(first.call_cut(), parent.call_cut());
    }

    #[test]
    fn forwarding_a_deeper_cutoff_uses_charged_prefixes_without_inventing_site_counts() {
        let leaf_cut = child_cut();
        let grant = budget(leaf_cut.key.clone(), leaf_cut.limit);
        let mut middle = switch();
        middle
            .enable_call_budget(grant.key.clone(), Some(grant.clone()))
            .unwrap();
        let first_checkpoint = batch([(ACTIVE, site(1, 1, 1))]);
        middle
            .try_merge_descendant_counts(first_checkpoint.clone())
            .unwrap();
        middle.choose("todo.id", true, true);

        let Err(DescendantMergeError::CallCut(forwarded)) = middle.try_merge_descendant_cutoff(
            batch([(ACTIVE, site(3, 2, 3))]),
            Some(&first_checkpoint),
            &leaf_cut,
        ) else {
            panic!("middle descendant must reach its own limit");
        };
        assert_eq!(forwarded.selected_infections, 1);
        assert!(middle.call_cut_clocked());
        let visible = middle.descendant_counts();
        assert_eq!(
            visible,
            batch([(ACTIVE, site(1, 1, 1)), ("todo.id", site(1, 0, 1))])
        );

        let mut root = switch();
        root.enable_call_budget(grant.key.clone(), Some(grant))
            .unwrap();
        root.try_merge_descendant_counts(first_checkpoint.clone())
            .unwrap();
        root.choose(ACTIVE, true, false);
        let prefix = root.descendant_counts();
        assert!(matches!(
            root.try_merge_descendant_cutoff(visible.clone(), Some(&first_checkpoint), &forwarded),
            Err(DescendantMergeError::Invalid(_))
        ));
        assert!(matches!(
            root.try_merge_forwarded_descendant_cutoff(visible, Some(&first_checkpoint), &forwarded),
            Err(DescendantMergeError::CallCut(actual))
                if actual.evaluations == 4 && actual.selected_infections == 2
        ));
        assert!(root.call_cut_clocked());
        assert_eq!(root.descendant_counts(), prefix);
    }

    #[test]
    fn forwarded_cutoffs_reject_impossible_visible_counts_and_uncharged_prefixes() {
        let cut = child_cut();
        let mut parent = switch();
        parent
            .enable_call_budget(cut.key.clone(), Some(budget(cut.key.clone(), cut.limit)))
            .unwrap();
        parent.choose("todo.id", true, true);
        let original = parent.descendant_counts();
        let uncharged = batch([(ACTIVE, site(1, 1, 1))]);
        let wrong_route = CallCut {
            key: key("different"),
            ..cut.clone()
        };

        for (current, previous, receipt) in [
            (batch([(ACTIVE, site(3, 3, 3))]), None, &cut),
            (batch([("todo.id", site(2, 0, 2))]), None, &cut),
            (batch([(ACTIVE, site(4, 2, 2))]), None, &cut),
            (uncharged.clone(), Some(&uncharged), &cut),
            (batch([("todo.id", site(1, 0, 1))]), Some(&uncharged), &cut),
            (uncharged.clone(), None, &wrong_route),
        ] {
            assert!(matches!(
                parent.try_merge_forwarded_descendant_cutoff(current, previous, receipt),
                Err(DescendantMergeError::Invalid(_))
            ));
        }

        assert!(parent.call_cut().is_none());
        assert_eq!(parent.descendant_counts(), original);
    }

    #[test]
    fn inconsistent_terminal_cutoffs_leave_the_parent_switch_unchanged() {
        let cut = child_cut();
        let completed = batch([(ACTIVE, site(3, 2, 3))]);
        let mut parent = switch();

        assert!(matches!(
            parent.try_merge_descendant_cutoff(completed.clone(), None, &cut),
            Err(DescendantMergeError::Invalid(_))
        ));
        parent
            .enable_call_budget(cut.key.clone(), Some(budget(cut.key.clone(), cut.limit)))
            .unwrap();
        parent.choose("todo.id", true, false);

        let wrong_route = CallCut {
            key: key("someone else"),
            ..cut.clone()
        };
        let wrong_limit = CallCut {
            limit: 2,
            evaluations: 3,
            ..cut.clone()
        };
        let wrong_cut = CallCut {
            evaluations: 5,
            ..cut.clone()
        };
        let wrong_infections = CallCut {
            selected_infections: 1,
            ..cut.clone()
        };
        let uncharged_prefix = batch([(ACTIVE, site(1, 1, 1))]);
        let invalid_delta = batch([(ACTIVE, site(2, 0, 2))]);

        for (current, previous, receipt) in [
            (completed.clone(), None, &wrong_route),
            (batch([(ACTIVE, site(2, 2, 2))]), None, &wrong_limit),
            (completed.clone(), None, &wrong_cut),
            (completed.clone(), None, &wrong_infections),
            (completed.clone(), Some(&uncharged_prefix), &cut),
            (completed, Some(&invalid_delta), &cut),
        ] {
            assert!(matches!(
                parent.try_merge_descendant_cutoff(current, previous, receipt),
                Err(DescendantMergeError::Invalid(_))
            ));
        }

        assert!(parent.call_cut().is_none());
        assert_eq!(
            parent.descendant_counts(),
            batch([("todo.id", site(1, 1, 1))])
        );
        parent.choose("todo.id", true, false);
        parent.choose("todo.id", true, false);
        assert!(parent.try_choose("todo.id", true, false).is_err());
        assert!(!parent.call_cut_clocked());
    }

    #[test]
    fn validating_unread_checkpoints_cannot_spend_the_parent_grant() {
        let cut = child_cut();
        let mut parent = switch();
        parent
            .enable_call_budget(cut.key.clone(), Some(budget(cut.key.clone(), cut.limit)))
            .unwrap();
        let first = batch([(ACTIVE, site(1, 0, 0))]);
        let second = batch([(ACTIVE, site(2, 1, 1))]);
        let impossible = batch([(ACTIVE, site(3, 3, 3))]);
        let wrong_selector = DescendantCounts {
            active: None,
            sites: BTreeMap::new(),
        };
        parent
            .validate_descendant_snapshot(first.clone(), None)
            .unwrap();
        parent
            .validate_descendant_snapshot(second.clone(), Some(&first))
            .unwrap();

        for result in [
            parent.validate_descendant_snapshot(impossible, Some(&second)),
            parent.validate_descendant_snapshot(first, Some(&second)),
            parent.validate_descendant_snapshot(wrong_selector, None),
        ] {
            assert!(matches!(result, Err(DescendantMergeError::Invalid(_))));
        }

        assert!(parent.descendant_counts().sites.is_empty());
        for _ in 0..cut.limit {
            parent.try_choose(ACTIVE, true, false).unwrap();
        }
        assert!(parent.try_choose(ACTIVE, true, false).is_err());
        assert!(!parent.call_cut_clocked());
    }

    #[test]
    fn completed_child_counts_become_clocked_parent_evidence() {
        let mut parent = switch();
        let mut child = switch();
        assert!(!parent.choose(ACTIVE, true, false));
        assert!(child.choose("todo.id", true, false));
        assert!(!child.choose(ACTIVE, true, false));
        parent
            .try_merge_descendant_counts(child.descendant_counts())
            .unwrap();

        let observation = ObservationEvidence::new(key("child"), &[json!(false)]).unwrap();
        let evidence = parent.evidence(observation);
        assert!(evidence.clocked);
        assert_eq!(evidence.active.as_deref(), Some(ACTIVE));
        assert_eq!(evidence.sites[ACTIVE], site(2, 2, 2));
        assert_eq!(evidence.sites["todo.id"], site(1, 1, 1));
    }

    #[test]
    fn invalid_merge_cannot_change_local_counts_or_charge_the_meter() {
        let mut parent = switch();
        let key = key("retry");
        parent
            .enable_call_budget(
                key.clone(),
                Some(CallBudget {
                    key: key.clone(),
                    active_site: ACTIVE.into(),
                    limit: 2,
                    baseline: CallBudgetBaseline::Stable,
                }),
            )
            .unwrap();
        assert!(!parent.choose(ACTIVE, true, false));
        let before = parent.descendant_counts();
        for invalid in [
            batch([(ACTIVE, site(1, 1, 1)), ("todo.other", site(1, 2, 1))]),
            batch([
                (ACTIVE, site(u64::MAX, 0, 0)),
                ("todo.other", site(1, 0, 0)),
            ]),
            batch([(ACTIVE, site(u64::MAX, 0, 0))]),
            DescendantCounts {
                active: None,
                sites: before.sites.clone(),
            },
        ] {
            assert!(matches!(
                parent.try_merge_descendant_counts(invalid),
                Err(DescendantMergeError::Invalid(_))
            ));
            assert_eq!(parent.descendant_counts(), before);
        }
        assert!(!parent.choose(ACTIVE, true, false));
        let cut = parent.try_choose(ACTIVE, true, false).unwrap_err();
        assert_eq!(cut.evaluations, 3);
        assert_eq!(cut.selected_infections, 2);
        assert!(!parent.call_cut_clocked());
        assert!(matches!(
            parent.try_merge_descendant_counts(batch([(ACTIVE, site(1, 1, 1))])),
            Err(DescendantMergeError::CallCut(_))
        ));
        assert!(!parent.call_cut_clocked());
    }

    #[test]
    fn one_descendant_crossing_keeps_the_first_cut_and_no_partial_sites() {
        let mut parent = switch();
        let route = key("crossing");
        parent
            .enable_call_budget(
                route.clone(),
                Some(CallBudget {
                    key: route.clone(),
                    active_site: ACTIVE.into(),
                    limit: 3,
                    baseline: CallBudgetBaseline::Stable,
                }),
            )
            .unwrap();
        assert!(!parent.choose(ACTIVE, true, false));
        let before = parent.descendant_counts();
        let Err(DescendantMergeError::CallCut(cut)) = parent.try_merge_descendant_counts(batch([
            (ACTIVE, site(3, 3, 3)),
            ("todo.other", site(1, 0, 1)),
        ])) else {
            panic!("expected child batch to cross the limit")
        };
        assert_eq!(cut.key, route);
        assert_eq!(cut.evaluations, 4);
        assert_eq!(cut.selected_infections, 2);
        assert_eq!(parent.descendant_counts(), before);
        assert!(parent.call_cut_clocked());
        assert_eq!(parent.try_choose(ACTIVE, false, true), Err(cut));
    }

    #[test]
    fn a_later_route_inherits_the_shared_descendant_cutoff_provenance() {
        let meter = TestCallMeter::new(TestCallBudget {
            law: key("first").law,
            test: key("first").test,
            active_site: ACTIVE.into(),
            limit: 2,
            baseline: CallBudgetBaseline::Stable,
        })
        .unwrap();
        let mut first = switch();
        let mut second = switch();
        first.enable_test_call_budget(key("first"), &meter).unwrap();
        second
            .enable_test_call_budget(key("second"), &meter)
            .unwrap();
        first
            .try_merge_descendant_counts(batch([(ACTIVE, site(2, 1, 2))]))
            .unwrap();

        let cut = second.try_choose("todo.other", true, true).unwrap_err();
        assert_eq!(cut.key, key("second"));
        assert_eq!(cut.evaluations, 3);
        assert_eq!(cut.selected_infections, 1);
        assert_eq!(first.call_cut(), Some(cut.as_ref()));
        assert!(first.call_cut_clocked() && second.call_cut_clocked());
        assert!(second.descendant_counts().sites.is_empty());
    }

    #[test]
    fn descendant_snapshots_merge_only_new_counts_and_sites() {
        let first = batch([(ACTIVE, site(1, 1, 1)), ("todo.id", site(8, 0, 8))]);
        let next = batch([
            (ACTIVE, site(3, 2, 1)),
            ("todo.id", site(8, 0, 8)),
            ("todo.other", SiteCount::default()),
        ]);
        let mut parent = switch();
        parent.try_choose(ACTIVE, false, true).unwrap();
        parent
            .try_merge_descendant_snapshot(first.clone(), None)
            .unwrap();
        parent
            .try_merge_descendant_snapshot(next.clone(), Some(&first))
            .unwrap();
        parent
            .try_merge_descendant_snapshot(next.clone(), Some(&next))
            .unwrap();
        assert_eq!(parent.count(ACTIVE), Some(site(4, 3, 1)));
        assert_eq!(parent.count("todo.id"), Some(site(8, 0, 8)));
        assert_eq!(parent.count("todo.other"), Some(SiteCount::default()));
    }

    #[test]
    fn incompatible_descendant_snapshots_do_not_change_parent_evidence() {
        let first = batch([(ACTIVE, site(3, 1, 1)), ("todo.id", site(3, 0, 0))]);
        let mut parent = switch();
        parent
            .try_merge_descendant_snapshot(first.clone(), None)
            .unwrap();
        let before = parent.descendant_counts();
        let next_id = ("todo.id", site(4, 1, 0));
        for invalid in [
            batch([(ACTIVE, site(2, 1, 1)), next_id]),
            batch([(ACTIVE, site(4, 0, 1)), next_id]),
            batch([(ACTIVE, site(4, 1, 0)), next_id]),
            batch([(ACTIVE, site(4, 3, 1)), next_id]),
            batch([(ACTIVE, site(4, 1, 3)), next_id]),
            batch([(ACTIVE, site(4, 1, 1))]),
            batch([(ACTIVE, site(4, 5, 1)), next_id]),
            batch([(ACTIVE, site(u64::MAX, 1, 1)), next_id]),
            DescendantCounts {
                active: None,
                sites: first.sites.clone(),
            },
        ] {
            assert!(matches!(
                parent.try_merge_descendant_snapshot(invalid, Some(&first)),
                Err(DescendantMergeError::Invalid(_))
            ));
            assert_eq!(parent.descendant_counts(), before);
        }
        let invalid_previous = batch([(ACTIVE, site(1, 2, 1)), next_id]);
        let valid_current = batch([(ACTIVE, site(4, 3, 1)), next_id]);
        assert!(matches!(
            parent.try_merge_descendant_snapshot(valid_current, Some(&invalid_previous)),
            Err(DescendantMergeError::Invalid(_))
        ));
        assert_eq!(parent.descendant_counts(), before);
    }

    #[test]
    fn descendant_snapshot_differences_keep_counts_above_javascript_safe_integers() {
        let exact = (1u64 << 53) + 1;
        let first = batch([(ACTIVE, site(exact, exact - 1, exact - 2))]);
        let next = batch([(ACTIVE, site(exact + 1, exact, exact - 1))]);
        let mut parent = switch();
        parent
            .try_merge_descendant_snapshot(first.clone(), None)
            .unwrap();
        parent
            .try_merge_descendant_snapshot(next.clone(), Some(&first))
            .unwrap();
        assert_eq!(parent.descendant_counts(), next);
    }

    #[test]
    fn a_descendant_update_charges_only_its_delta_and_preserves_a_clocked_cut() {
        let mut parent = switch();
        let route = key("child");
        parent
            .enable_call_budget(
                route.clone(),
                Some(CallBudget {
                    key: route.clone(),
                    active_site: ACTIVE.into(),
                    limit: 3,
                    baseline: CallBudgetBaseline::Stable,
                }),
            )
            .unwrap();
        let first = batch([(ACTIVE, site(2, 1, 1))]);
        let next = batch([(ACTIVE, site(3, 2, 1))]);
        parent
            .try_merge_descendant_snapshot(first.clone(), None)
            .unwrap();
        parent
            .try_merge_descendant_snapshot(next.clone(), Some(&first))
            .unwrap();

        let Err(DescendantMergeError::CallCut(cut)) =
            parent.try_merge_descendant_snapshot(batch([(ACTIVE, site(4, 3, 2))]), Some(&next))
        else {
            panic!("expected descendant update to cross the limit");
        };
        assert_eq!(cut.key, route);
        assert_eq!(cut.evaluations, 4);
        assert_eq!(cut.selected_infections, 2);
        assert_eq!(parent.descendant_counts(), next);
        assert!(parent.call_cut_clocked());
        assert_eq!(parent.try_choose(ACTIVE, false, true), Err(cut));
    }

    #[test]
    fn descendant_wire_requires_a_selector_and_unique_site_names() {
        assert!(serde_json::from_str::<DescendantCounts>(r#"{"sites":{}}"#).is_err());
        assert!(
            serde_json::from_str::<DescendantCounts>(
                r#"{
            "active": null,
            "sites": {
                "todo.id": {"evaluations":1,"infections":0,"original_true":0},
                "todo.id": {"evaluations":1,"infections":0,"original_true":0}
            }
        }"#
            )
            .is_err()
        );
        let value =
            serde_json::from_str::<DescendantCounts>(r#"{"active":null,"sites":{}}"#).unwrap();
        assert_eq!(value.active, None);
    }

    #[test]
    fn a_local_call_cannot_wrap_a_saturated_imported_site() {
        let mut parent = switch();
        let saturated = site(u64::MAX, u64::MAX, 0);
        parent
            .try_merge_descendant_counts(batch([(ACTIVE, saturated)]))
            .unwrap();
        let overflow = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parent.choose(ACTIVE, true, false);
        }));
        assert!(overflow.is_err());
        assert_eq!(parent.count(ACTIVE), Some(saturated));
    }
}
