//! Runtime mutation sites with explicitly supplied original and replacement behavior.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, btree_map::Entry},
    io,
};

use serde::{Deserialize, Serialize};

mod aggregate_work;
mod call_budget;
mod classification;
mod descendant;
mod effects;
mod oracle;
mod oracle_key;
mod progress;
mod replay_plan;
mod scoped;

use crate::evidence::ObservationRoute;

pub use aggregate_work::{AggregateWork, RuntimeRouteWork, runtime_route_work};
pub use call_budget::{
    CallBudget, CallBudgetBaseline, CallCut, CallCutJudgment, CallPlan, ProcessCallCut,
    TestCallBudget, TestCallMeter, UnjudgedCallCutReason, call_budgets, judge_call_cut,
    judge_test_call_cut, test_call_baseline, test_call_budget, validates_call_cut,
};
pub use classification::{
    RuntimeClassification, RuntimeDiagnostic, RuntimeEvidence, RuntimeRouteDiagnostic,
    RuntimeWorkDiagnostic, RuntimeWorkPolicy, classify_runtime, index_runtime_evidence,
};
pub use descendant::{DescendantCounts, DescendantMergeError};
pub use effects::EffectDifference;
pub use oracle::{OracleSurvey, judge_oracle_runs};
pub use oracle_key::OracleKeyIndex;
pub use progress::{
    NO_PROGRESS_IDLE_MS, PROGRESS_CUT_ENV, PROGRESS_CUT_EXIT_CODE, PROGRESS_PLAN_ENV,
    ProcessProgressCut, ProgressCut, ProgressPlan, progress_routes, validates_progress_cut,
};
pub use replay_plan::{
    MutationCoverage, MutationHistory, MutationOutcome, MutationReplay, MutationReplayPlan,
};
#[cfg(not(target_arch = "wasm32"))]
pub use scoped::with_bounded_mutation_switch;
pub use scoped::{PrimitiveComparison, compare_scoped, with_mutation_switch};

use call_budget::{CallMeter, valid_route};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SiteCount {
    pub evaluations: u64,
    pub infections: u64,
    pub original_true: u64,
}

impl SiteCount {
    fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            evaluations: self.evaluations.checked_add(other.evaluations)?,
            infections: self.infections.checked_add(other.infections)?,
            original_true: self.original_true.checked_add(other.original_true)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparison {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
    NotEqual,
}

impl Comparison {
    fn alternate(self) -> Self {
        match self {
            Self::Less => Self::LessEqual,
            Self::LessEqual => Self::Less,
            Self::Greater => Self::GreaterEqual,
            Self::GreaterEqual => Self::Greater,
            Self::Equal => Self::NotEqual,
            Self::NotEqual => Self::Equal,
        }
    }

    fn matches(self, ordering: Option<Ordering>) -> bool {
        match self {
            Self::Less => ordering == Some(Ordering::Less),
            Self::LessEqual => matches!(ordering, Some(Ordering::Less | Ordering::Equal)),
            Self::Greater => ordering == Some(Ordering::Greater),
            Self::GreaterEqual => matches!(ordering, Some(Ordering::Greater | Ordering::Equal)),
            Self::Equal => ordering == Some(Ordering::Equal),
            Self::NotEqual => ordering != Some(Ordering::Equal),
        }
    }
}

/// Runtime selector and capture destination assigned by `tenkei runtime-gap`.
pub const ACTIVE_MUTATION_ENV: &str = "TENKEI_ORACLE_ACTIVE_MUTATION";
/// Exit status reserved by runtime adapters for a single final routed violation.
pub const RUNTIME_VIOLATION_EXIT_CODE: u8 = 86;
pub const RUNTIME_CAPTURE_ENV: &str = "TENKEI_ORACLE_RUNTIME_FILE";
pub const RUNTIME_SITES_ENV: &str = "TENKEI_ORACLE_RUNTIME_SITES";
pub const CALL_BUDGET_ENV: &str = "TENKEI_ORACLE_CALL_BUDGET_FILE";
pub const CALL_CUT_ENV: &str = "TENKEI_ORACLE_CALL_CUT_FILE";
pub const CALL_CUT_EXIT_CODE: u8 = 87;

#[derive(Default)]
pub struct MutationSwitch {
    active: Option<String>,
    counts: BTreeMap<String, SiteCount>,
    meter: Option<CallMeter>,
    progress_route: Option<ObservationRoute>,
    descendant_clocked: bool,
}

impl MutationSwitch {
    /// An inactive switch measures clean execution. Each active run applies one named mutation.
    pub fn new(active: Option<String>) -> Self {
        Self {
            active,
            ..Self::default()
        }
    }

    /// Create the switch selected by the native runtime mutation runner.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_environment() -> Result<Self, std::env::VarError> {
        let mut switch = match std::env::var(ACTIVE_MUTATION_ENV) {
            Ok(site) => Self::new(Some(site)),
            Err(std::env::VarError::NotPresent) => Self::default(),
            Err(error) => return Err(error),
        };
        match std::env::var(RUNTIME_SITES_ENV) {
            Ok(sites) => {
                for site in sites.lines().filter(|site| !site.is_empty()) {
                    switch.declare(site);
                }
            }
            Err(std::env::VarError::NotPresent) => {}
            Err(error) => return Err(error),
        }
        Ok(switch)
    }

    /// Declare a site even if this route never evaluates it.
    pub fn declare(&mut self, site: &str) {
        self.counts.entry(site.to_owned()).or_default();
    }

    /// Opt one fresh switch into liveness evidence for this route.
    pub fn enable_progress_tracking(&mut self, key: ObservationRoute) -> io::Result<()> {
        if !valid_route(&key)
            || self.progress_route.is_some()
            || self.counts.values().any(|count| count.evaluations != 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "progress tracking requires a fresh switch and a reproducible observation route",
            ));
        }
        self.progress_route = Some(key);
        Ok(())
    }

    /// Declare a synchronous route before evaluating any instrumented calls.
    pub fn enable_call_budget(
        &mut self,
        key: ObservationRoute,
        budget: Option<CallBudget>,
    ) -> io::Result<()> {
        self.require_fresh_meter()?;
        if !valid_route(&key)
            || budget.as_ref().is_some_and(|budget| {
                !budget.is_valid()
                    || budget.key != key
                    || Some(budget.active_site.as_str()) != self.active.as_deref()
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "call budget must match the declared route and active mutation",
            ));
        }
        self.meter = Some(CallMeter::new(key, budget));
        Ok(())
    }

    /// Attach a fresh route to this test execution's shared comparison meter.
    pub fn enable_test_call_budget(
        &mut self,
        key: ObservationRoute,
        meter: &TestCallMeter,
    ) -> io::Result<()> {
        self.require_fresh_meter()?;
        if !meter.matches(&key, self.active.as_deref()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "test call budget must match the declared test, route and active mutation",
            ));
        }
        self.meter = Some(CallMeter::for_test(key, meter));
        Ok(())
    }

    fn require_fresh_meter(&self) -> io::Result<()> {
        if self.meter.is_some() || self.counts.values().any(|count| count.evaluations != 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "call budget must be declared once before the first comparison",
            ));
        }
        Ok(())
    }

    /// Capture the switch and the complete ordered observations of its test route.
    pub fn evidence(&self, observation: crate::evidence::ObservationEvidence) -> RuntimeEvidence {
        let bounded_calls = self
            .meter
            .as_ref()
            .is_some_and(|meter| &meter.key == observation.key());
        let progress_tracking = self.progress_route.as_ref() == Some(observation.key());
        RuntimeEvidence {
            observation,
            active: self.active.clone(),
            sites: self.counts.clone(),
            work: None,
            bounded_calls,
            progress_tracking,
            clocked: self.descendant_clocked,
        }
    }

    /// Measure a Boolean decision and return the selected branch value.
    pub fn choose(&mut self, site: &str, original: bool, replacement: bool) -> bool {
        self.try_choose(site, original, replacement)
            .unwrap_or_else(|cut| stop_on_call_cut(*cut, self.call_cut_clocked()))
    }

    /// Measure a decision, returning the same receipt after the first cut.
    pub fn try_choose(
        &mut self,
        site: &str,
        original: bool,
        replacement: bool,
    ) -> Result<bool, Box<CallCut>> {
        let infected = original != replacement;
        let selected = self.active.as_deref() == Some(site);
        let entry = self.counts.entry(site.into());
        let count = match &entry {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(_) => SiteCount::default(),
        }
        .checked_add(SiteCount {
            evaluations: 1,
            infections: u64::from(infected),
            original_true: u64::from(original),
        })
        .expect("mutation site counts overflow");
        if let Some(meter) = &mut self.meter {
            meter.before_call(selected && infected)?;
        }
        entry.and_modify(|entry| *entry = count).or_insert(count);
        Ok(if selected { replacement } else { original })
    }

    /// Compare one ordering and try its boundary or equality counterpart.
    /// Pass `None` for unordered operands, such as a floating-point NaN.
    pub fn compare(
        &mut self,
        site: &str,
        operator: Comparison,
        ordering: Option<Ordering>,
    ) -> bool {
        self.try_compare(site, operator, ordering)
            .unwrap_or_else(|cut| stop_on_call_cut(*cut, self.call_cut_clocked()))
    }

    /// Compare an ordering, returning the receipt when the call is blocked.
    pub fn try_compare(
        &mut self,
        site: &str,
        operator: Comparison,
        ordering: Option<Ordering>,
    ) -> Result<bool, Box<CallCut>> {
        self.try_choose(
            site,
            operator.matches(ordering),
            operator.alternate().matches(ordering),
        )
    }

    pub fn count(&self, site: &str) -> Option<SiteCount> {
        self.counts.get(site).copied()
    }

    /// The first blocked comparison, when this scope has exceeded its budget.
    pub fn call_cut(&self) -> Option<&CallCut> {
        self.meter.as_ref().and_then(CallMeter::cut)
    }

    /// Whether descendant work had influenced the meter when its first cutoff occurred.
    pub fn call_cut_clocked(&self) -> bool {
        self.meter.as_ref().is_some_and(CallMeter::cut_clocked)
    }
}

fn stop_on_call_cut(cut: CallCut, clocked: bool) -> ! {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = std::env::var_os(CALL_CUT_ENV) {
        use std::{fs::File, io::Write};

        let write = || -> io::Result<()> {
            let mut file = File::create_new(path)?;
            serde_json::to_writer(
                &mut file,
                &ProcessCallCut {
                    pid: std::process::id(),
                    cut,
                    clocked,
                },
            )?;
            file.write_all(b"\n")
        };
        match write() {
            Ok(()) => std::process::exit(i32::from(CALL_CUT_EXIT_CODE)),
            Err(error) => panic!("could not record call budget cut: {error}"),
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = clocked;
    panic!("call budget exceeded at {} evaluations", cut.evaluations);
}

impl RuntimeEvidence {
    /// Append the route's digest and site counters to the native runner's capture.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn append_to_capture(&self) -> std::io::Result<()> {
        use std::{env, io};

        let Some(path) = env::var_os(RUNTIME_CAPTURE_ENV) else {
            return Ok(());
        };
        if !self.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid runtime mutation evidence",
            ));
        }
        crate::evidence::write_capture_record(path, self)
    }
}
