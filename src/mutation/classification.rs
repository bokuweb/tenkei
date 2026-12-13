use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as _, MapAccess, Visitor},
};

use super::SiteCount;
use crate::{
    evidence::{ObservationEvidence, ObservationRoute},
    probe::WorkBound,
};

/// One route's ordered observation digest and complete declared site counts.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEvidence {
    pub observation: ObservationEvidence,
    #[serde(deserialize_with = "Option::deserialize")]
    pub active: Option<String>,
    #[serde(deserialize_with = "deserialize_sites")]
    pub sites: BTreeMap<String, SiteCount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<RuntimeWorkPolicy>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bounded_calls: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub progress_tracking: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clocked: bool,
}

impl RuntimeEvidence {
    pub fn is_valid(&self) -> bool {
        self.observation.is_valid()
            && self.active.as_deref().is_none_or(valid_site)
            && self.work.is_none_or(RuntimeWorkPolicy::is_valid)
            && valid_sites(&self.sites)
    }

    pub(super) fn evaluation_count(&self) -> Option<u64> {
        self.sites
            .values()
            .try_fold(0u64, |total, site| total.checked_add(site.evaluations))
    }
}

/// Opt a reproducible route into comparing deterministic site evaluations.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeWorkPolicy {
    /// When set, allow at most this ratio of active to baseline evaluations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio_hundredths: Option<u32>,
}

impl RuntimeWorkPolicy {
    fn is_valid(self) -> bool {
        self.ratio_hundredths
            .is_none_or(|ratio| WorkBound::from_hundredths(ratio).is_some())
    }
}

pub(super) fn valid_site(site: &str) -> bool {
    !site.is_empty() && site == site.trim() && !site.chars().any(char::is_control)
}

pub(super) fn valid_sites(sites: &BTreeMap<String, SiteCount>) -> bool {
    sites.iter().all(|(site, count)| {
        valid_site(site)
            && count.infections <= count.evaluations
            && count.original_true <= count.evaluations
    })
}

/// Index validated route captures and reject duplicate routes within one run.
pub fn index_runtime_evidence(
    records: Vec<RuntimeEvidence>,
) -> serde_json::Result<BTreeMap<ObservationRoute, RuntimeEvidence>> {
    let mut routes = BTreeMap::new();
    for record in records {
        if !record.is_valid() {
            return Err(serde_json::Error::custom("invalid runtime capture record"));
        }
        let key = record.observation.key().clone();
        if routes.insert(key, record).is_some() {
            return Err(serde_json::Error::custom("duplicate runtime capture route"));
        }
    }
    Ok(routes)
}

pub(super) fn deserialize_sites<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, SiteCount>, D::Error> {
    struct Sites;

    impl<'de> Visitor<'de> for Sites {
        type Value = BTreeMap<String, SiteCount>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("site counts keyed by unique site names")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut sites = BTreeMap::new();
            while let Some((site, count)) = map.next_entry()? {
                if sites.insert(site, count).is_some() {
                    return Err(A::Error::custom("duplicate runtime mutation site"));
                }
            }
            Ok(sites)
        }
    }

    deserializer.deserialize_map(Sites)
}

// A proven change takes precedence over gaps in other routes.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeClassification {
    Unreached,
    NotInfected,
    NotObserved,
    Indeterminate,
    ExtraWork,
    NotJudged,
}

/// Measured increase in total site evaluations on an opted-in route.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeWorkDiagnostic {
    pub baseline: u64,
    pub observed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio_hundredths: Option<u32>,
    pub exceeded: bool,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeRouteDiagnostic {
    pub key: ObservationRoute,
    pub classification: RuntimeClassification,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<RuntimeWorkDiagnostic>,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeDiagnostic {
    pub classification: RuntimeClassification,
    pub routes: Vec<RuntimeRouteDiagnostic>,
}

/// Compare each route with its clean replay before using the active run as evidence.
pub fn classify_runtime(
    site: &str,
    first: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    repeat: &BTreeMap<ObservationRoute, RuntimeEvidence>,
    mutant: &BTreeMap<ObservationRoute, RuntimeEvidence>,
) -> RuntimeDiagnostic {
    let keys: BTreeSet<_> = first
        .keys()
        .chain(repeat.keys())
        .chain(mutant.keys())
        .collect();
    let routes: Vec<_> = keys
        .into_iter()
        .map(|key| {
            let (classification, work) =
                classify_route(site, key, first.get(key), repeat.get(key), mutant.get(key));
            RuntimeRouteDiagnostic {
                key: key.clone(),
                classification,
                work,
            }
        })
        .collect();
    let classification = routes
        .iter()
        .map(|route| route.classification)
        .max()
        .unwrap_or(RuntimeClassification::Indeterminate);
    RuntimeDiagnostic {
        classification,
        routes,
    }
}

fn classify_route(
    site: &str,
    key: &ObservationRoute,
    first: Option<&RuntimeEvidence>,
    repeat: Option<&RuntimeEvidence>,
    mutant: Option<&RuntimeEvidence>,
) -> (RuntimeClassification, Option<RuntimeWorkDiagnostic>) {
    use RuntimeClassification::*;

    let (Some(first), Some(repeat), Some(mutant)) = (first, repeat, mutant) else {
        return (Indeterminate, None);
    };
    if first.observation != repeat.observation
        || first.sites != repeat.sites
        || first.active.is_some()
        || repeat.active.is_some()
        || mutant.active.as_deref() != Some(site)
        || first.observation.key() != key
        || mutant.observation.key() != key
        || !first.is_valid()
        || !repeat.is_valid()
        || !mutant.is_valid()
        || !first.sites.keys().eq(mutant.sites.keys())
    {
        return (Indeterminate, None);
    }

    let (Some(clean), Some(active)) = (first.sites.get(site), mutant.sites.get(site)) else {
        return (Indeterminate, None);
    };
    let observed_change = first.observation.digest() != mutant.observation.digest();
    let work = if clean.infections > 0 && active.infections > 0 {
        increased_work(first, repeat, mutant)
    } else {
        None
    };
    let classification = match (clean.infections, active.infections) {
        (0, 0) if !observed_change && first.sites == mutant.sites => {
            if clean.evaluations == 0 {
                Unreached
            } else {
                NotInfected
            }
        }
        (0, _) | (_, 0) => Indeterminate,
        _ if observed_change => NotJudged,
        _ if work.is_some() => ExtraWork,
        _ => NotObserved,
    };
    (classification, work)
}

fn increased_work(
    clean: &RuntimeEvidence,
    repeat: &RuntimeEvidence,
    active: &RuntimeEvidence,
) -> Option<RuntimeWorkDiagnostic> {
    let policy = clean.work?;
    if clean.clocked
        || repeat.clocked
        || active.clocked
        || repeat.work != Some(policy)
        || active.work != Some(policy)
    {
        return None;
    }
    let baseline = clean.evaluation_count()?;
    let observed = active.evaluation_count()?;
    if observed <= baseline {
        return None;
    }
    let exceeded = policy
        .ratio_hundredths
        .and_then(WorkBound::from_hundredths)
        .is_some_and(|bound| bound.check(baseline, observed).is_err());
    Some(RuntimeWorkDiagnostic {
        baseline,
        observed,
        ratio_hundredths: policy.ratio_hundredths,
        exceeded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::HistoryRoute;
    use serde_json::json;

    const SITE: &str = "eligibility boundary";

    fn evidence(
        route: &str,
        active: Option<&str>,
        count: SiteCount,
        observation: i32,
    ) -> RuntimeEvidence {
        let key = ObservationRoute {
            law: "eligibility".into(),
            test: "published decision".into(),
            route: HistoryRoute::FixedHistory { id: route.into() },
        };
        RuntimeEvidence {
            observation: ObservationEvidence::new(key, &[json!(observation)]).unwrap(),
            active: active.map(str::to_owned),
            sites: BTreeMap::from([(SITE.into(), count)]),
            work: None,
            bounded_calls: false,
            progress_tracking: false,
            clocked: false,
        }
    }

    fn manifest(
        evidence: impl IntoIterator<Item = RuntimeEvidence>,
    ) -> BTreeMap<ObservationRoute, RuntimeEvidence> {
        evidence
            .into_iter()
            .map(|record| (record.observation.key().clone(), record))
            .collect()
    }

    fn count(evaluations: u64, infections: u64) -> SiteCount {
        SiteCount {
            evaluations,
            infections,
            original_true: 0,
        }
    }

    fn compare(
        first: RuntimeEvidence,
        repeat: RuntimeEvidence,
        mutant: RuntimeEvidence,
    ) -> RuntimeClassification {
        compare_routes(first, repeat, mutant).classification
    }

    fn compare_routes(
        first: RuntimeEvidence,
        repeat: RuntimeEvidence,
        mutant: RuntimeEvidence,
    ) -> RuntimeDiagnostic {
        classify_runtime(
            SITE,
            &manifest([first]),
            &manifest([repeat]),
            &manifest([mutant]),
        )
    }

    #[test]
    fn separates_unreached_uninfected_unobserved_and_unjudged() {
        use RuntimeClassification::*;

        for (site_count, observed, expected) in [
            (count(0, 0), 1, Unreached),
            (count(1, 0), 1, NotInfected),
            (count(1, 1), 1, NotObserved),
            (count(1, 1), 2, NotJudged),
        ] {
            let clean = evidence("case", None, site_count, 1);
            let mutant = evidence("case", Some(SITE), site_count, observed);
            assert_eq!(compare(clean.clone(), clean, mutant), expected);
        }
    }

    #[test]
    fn accepts_follow_on_site_changes_only_after_proven_infection() {
        use RuntimeClassification::*;

        let clean = evidence("case", None, count(1, 1), 1);
        let mutant = evidence("case", Some(SITE), count(2, 1), 2);
        assert_eq!(compare(clean.clone(), clean, mutant), NotJudged);

        let clean = evidence("case", None, count(1, 0), 1);
        let mutant = evidence("case", Some(SITE), count(2, 0), 1);
        assert_eq!(compare(clean.clone(), clean.clone(), mutant), Indeterminate);
        let mutant = evidence("case", Some(SITE), count(1, 0), 2);
        assert_eq!(compare(clean.clone(), clean.clone(), mutant), Indeterminate);
        let mutant = evidence("case", Some(SITE), count(1, 1), 2);
        assert_eq!(compare(clean.clone(), clean, mutant), Indeterminate);
    }

    #[test]
    fn does_not_credit_unstable_or_incomplete_evidence() {
        use RuntimeClassification::*;

        let clean = evidence("case", None, count(1, 1), 1);
        let mutant = evidence("case", Some(SITE), count(1, 1), 2);
        let repeat = evidence("case", None, count(1, 1), 0);
        assert_eq!(
            compare(clean.clone(), repeat, mutant.clone()),
            Indeterminate
        );
        let repeat = evidence("case", None, count(2, 1), 1);
        assert_eq!(
            compare(clean.clone(), repeat, mutant.clone()),
            Indeterminate
        );

        let mut undeclared = mutant.clone();
        undeclared.sites.remove(SITE);
        assert_eq!(
            compare(clean.clone(), clean.clone(), undeclared),
            Indeterminate
        );
        let mut extra_site = mutant.clone();
        extra_site
            .sites
            .insert("extra".into(), SiteCount::default());
        assert_eq!(
            compare(clean.clone(), clean.clone(), extra_site),
            Indeterminate
        );
        let wrong_mutant = evidence("case", Some("elsewhere"), count(1, 1), 2);
        assert_eq!(
            compare(clean.clone(), clean.clone(), wrong_mutant),
            Indeterminate
        );
        let unexpected_clean = evidence("case", Some(SITE), count(1, 1), 1);
        assert_eq!(
            compare(unexpected_clean.clone(), unexpected_clean, mutant.clone()),
            Indeterminate
        );

        let missing = BTreeMap::new();
        let first = manifest([clean]);
        let result = classify_runtime(SITE, &first, &first, &missing);
        assert_eq!(result.classification, Indeterminate);
        assert_eq!(result.routes.len(), 1);
        let result = classify_runtime(SITE, &missing, &missing, &missing);
        assert_eq!(result.classification, Indeterminate);
        assert!(result.routes.is_empty());
    }

    #[test]
    fn reports_positive_evidence_alongside_incomplete_routes() {
        let first = manifest([
            evidence("changed", None, count(1, 1), 1),
            evidence("missing", None, count(0, 0), 1),
        ]);
        let mut other_route = evidence("missing", Some(SITE), count(0, 0), 1);
        other_route.sites.clear();
        let mutant = index_runtime_evidence(vec![
            evidence("changed", Some(SITE), count(1, 1), 2),
            other_route,
        ])
        .unwrap();
        let diagnostic = classify_runtime(SITE, &first, &first, &mutant);
        assert_eq!(diagnostic.classification, RuntimeClassification::NotJudged);
        assert_eq!(
            diagnostic
                .routes
                .into_iter()
                .map(|route| (route.key.route, route.classification))
                .collect::<Vec<_>>(),
            vec![
                (
                    HistoryRoute::FixedHistory {
                        id: "changed".into()
                    },
                    RuntimeClassification::NotJudged
                ),
                (
                    HistoryRoute::FixedHistory {
                        id: "missing".into()
                    },
                    RuntimeClassification::Indeterminate
                ),
            ]
        );
    }

    fn work_evidence(
        active: Option<&str>,
        other_evaluations: u64,
        ratio_hundredths: Option<u32>,
        observation: i32,
    ) -> RuntimeEvidence {
        let mut record = evidence("fixed work", active, count(9, 1), observation);
        record.work = Some(RuntimeWorkPolicy { ratio_hundredths });
        record
            .sites
            .insert("follow-on work".into(), count(other_evaluations, 0));
        record
    }

    #[test]
    fn compares_all_site_work_with_the_exact_hundredths_bound() {
        let clean = work_evidence(None, 16, Some(116), 1);
        for (other, observed, exceeded) in [(20, 29, false), (21, 30, true)] {
            let active = work_evidence(Some(SITE), other, Some(116), 1);
            let diagnostic = compare_routes(clean.clone(), clean.clone(), active);
            assert_eq!(diagnostic.classification, RuntimeClassification::ExtraWork);
            assert_eq!(
                diagnostic.routes[0].work,
                Some(RuntimeWorkDiagnostic {
                    baseline: 25,
                    observed,
                    ratio_hundredths: Some(116),
                    exceeded,
                })
            );
        }
    }

    #[test]
    fn work_without_a_bound_reports_growth_without_replacing_a_changed_observation() {
        let clean = work_evidence(None, 16, None, 1);
        for (observation, class) in [
            (1, RuntimeClassification::ExtraWork),
            (2, RuntimeClassification::NotJudged),
        ] {
            let active = work_evidence(Some(SITE), 21, None, observation);
            let diagnostic = compare_routes(clean.clone(), clean.clone(), active);
            assert_eq!(diagnostic.classification, class);
            assert_eq!(
                diagnostic.routes[0].work,
                Some(RuntimeWorkDiagnostic {
                    baseline: 25,
                    observed: 30,
                    ratio_hundredths: None,
                    exceeded: false,
                })
            );
        }
    }

    #[test]
    fn never_credits_unstable_unconfigured_or_overflowing_work() {
        let clean = work_evidence(None, 16, Some(116), 1);
        let active = work_evidence(Some(SITE), 21, Some(116), 1);
        let mut without_policy = active.clone();
        without_policy.work = None;
        let mut unstable_policy = clean.clone();
        unstable_policy.work = None;
        let mut uninfected_clean = clean.clone();
        uninfected_clean.sites.insert(SITE.into(), count(0, 0));
        let mut misrouted = active.clone();
        misrouted.observation = evidence("other route", Some(SITE), count(9, 1), 1).observation;

        for (first, repeat, mutant) in [
            (
                clean.clone(),
                work_evidence(None, 17, Some(116), 1),
                active.clone(),
            ),
            (clean.clone(), clean.clone(), without_policy),
            (clean.clone(), unstable_policy, active.clone()),
            (
                clean.clone(),
                clean.clone(),
                work_evidence(Some(SITE), 21, Some(117), 1),
            ),
            (
                clean.clone(),
                clean.clone(),
                work_evidence(Some(SITE), u64::MAX, Some(116), 1),
            ),
            (
                clean.clone(),
                clean.clone(),
                work_evidence(Some(SITE), 16, Some(116), 1),
            ),
            (uninfected_clean.clone(), uninfected_clean, active.clone()),
            (clean.clone(), clean.clone(), misrouted),
        ] {
            let diagnostic = compare_routes(first, repeat, mutant);
            assert!(diagnostic.routes.iter().all(|route| route.work.is_none()));
            assert_ne!(diagnostic.classification, RuntimeClassification::ExtraWork);
        }
    }

    #[test]
    fn clocked_runs_disqualify_work_but_still_compare_observations() {
        let clean = work_evidence(None, 16, Some(116), 1);
        for (observation, expected) in [
            (1, RuntimeClassification::NotObserved),
            (2, RuntimeClassification::NotJudged),
        ] {
            let active = work_evidence(Some(SITE), 21, Some(116), observation);
            for clocked_run in 0..3 {
                let mut rows = [clean.clone(), clean.clone(), active.clone()];
                rows[clocked_run].clocked = true;
                let [first, repeat, mutant] = rows;
                let result = compare_routes(first, repeat, mutant);
                assert_eq!(result.classification, expected);
                assert!(result.routes[0].work.is_none());
            }
        }
    }

    #[test]
    fn clocked_metadata_is_optional_and_roundtrips() {
        let mut row = work_evidence(None, 16, Some(116), 1);
        let encoded = serde_json::to_value(&row).unwrap();
        assert!(encoded.get("clocked").is_none());
        assert_eq!(
            serde_json::from_value::<RuntimeEvidence>(encoded).unwrap(),
            row
        );

        row.clocked = true;
        let encoded = serde_json::to_value(&row).unwrap();
        assert_eq!(encoded["clocked"], true);
        assert_eq!(
            serde_json::from_value::<RuntimeEvidence>(encoded).unwrap(),
            row
        );
    }

    #[test]
    fn changed_work_metadata_does_not_hide_a_proven_behavior_change() {
        let clean = work_evidence(None, 16, Some(116), 1);
        let repeat = work_evidence(None, 16, None, 1);
        let active = work_evidence(Some(SITE), 21, Some(116), 2);
        let diagnostic = compare_routes(clean, repeat, active);
        assert_eq!(diagnostic.classification, RuntimeClassification::NotJudged);
        assert!(diagnostic.routes[0].work.is_none());
    }

    #[test]
    fn work_metadata_roundtrips_without_changing_legacy_captures() {
        let mut record = evidence("case", None, count(1, 0), 1);
        let legacy = serde_json::to_value(&record).unwrap();
        assert!(legacy.get("work").is_none());
        assert_eq!(
            serde_json::from_value::<RuntimeEvidence>(legacy).unwrap(),
            record
        );

        record.work = Some(RuntimeWorkPolicy::default());
        assert_eq!(serde_json::to_value(&record).unwrap()["work"], json!({}));
        record.work = Some(RuntimeWorkPolicy {
            ratio_hundredths: Some(99),
        });
        assert!(!record.is_valid());
    }

    #[test]
    fn rejects_contradictory_counts_and_duplicate_sites() {
        let valid = evidence("case", Some(SITE), count(1, 1), 2);
        assert!(valid.is_valid());
        let invalid = evidence("case", Some(SITE), count(1, 2), 2);
        assert!(!invalid.is_valid());

        let observation = serde_json::to_string(&valid.observation).unwrap();
        let count = serde_json::to_string(&SiteCount::default()).unwrap();
        let invalid = format!(
            r#"{{"observation":{observation},"active":null,"sites":{{"{SITE}":{count},"{SITE}":{count}}}}}"#,
        );
        assert!(serde_json::from_str::<RuntimeEvidence>(&invalid).is_err());

        let invalid = format!(r#"{{"observation":{observation},"sites":{{"{SITE}":{count}}}}}"#);
        assert!(serde_json::from_str::<RuntimeEvidence>(&invalid).is_err());
    }

    #[test]
    fn indexes_valid_runs_and_rejects_invalid_or_duplicate_routes() {
        let clean = evidence("case", None, count(1, 1), 2);
        let key = clean.observation.key().clone();
        assert_eq!(
            index_runtime_evidence(vec![clean.clone()]).unwrap(),
            BTreeMap::from([(key, clean.clone())]),
        );
        assert!(index_runtime_evidence(vec![clean.clone(), clean]).is_err());

        let invalid = evidence("case", None, count(1, 2), 2);
        assert!(index_runtime_evidence(vec![invalid]).is_err());
    }
}
