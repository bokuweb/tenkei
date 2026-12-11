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

impl MutationSwitch {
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
        let calls = |sites: &BTreeMap<String, SiteCount>| {
            sites
                .values()
                .try_fold(0u64, |total, count| total.checked_add(count.evaluations))
        };
        let evaluations = calls(&batch.sites).ok_or_else(overflow)?;
        calls(&self.counts)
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
