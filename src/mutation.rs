//! Runtime mutation sites with explicitly supplied original and replacement behavior.

use std::{cmp::Ordering, collections::BTreeMap};

use serde::{Deserialize, Serialize};

mod classification;
mod scoped;

pub use classification::{
    RuntimeClassification, RuntimeDiagnostic, RuntimeEvidence, RuntimeRouteDiagnostic,
    RuntimeWorkDiagnostic, RuntimeWorkPolicy, classify_runtime, index_runtime_evidence,
};
pub use scoped::{PrimitiveComparison, compare_scoped, with_mutation_switch};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SiteCount {
    pub evaluations: u64,
    pub infections: u64,
    pub original_true: u64,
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

#[derive(Default)]
pub struct MutationSwitch {
    active: Option<String>,
    counts: BTreeMap<String, SiteCount>,
}

impl MutationSwitch {
    /// An inactive switch measures clean execution. Each active run applies one named mutation.
    pub fn new(active: Option<String>) -> Self {
        Self {
            active,
            counts: BTreeMap::new(),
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

    /// Capture the switch and the complete ordered observations of its test route.
    pub fn evidence(&self, observation: crate::evidence::ObservationEvidence) -> RuntimeEvidence {
        RuntimeEvidence {
            observation,
            active: self.active.clone(),
            sites: self.counts.clone(),
            work: None,
        }
    }

    /// Measure a Boolean decision and return the selected branch value.
    pub fn choose(&mut self, site: &str, original: bool, replacement: bool) -> bool {
        let count = self.counts.entry(site.into()).or_default();
        count.evaluations += 1;
        count.infections += u64::from(original != replacement);
        count.original_true += u64::from(original);
        if self.active.as_deref() == Some(site) {
            replacement
        } else {
            original
        }
    }

    /// Compare one ordering and try its boundary or equality counterpart.
    /// Pass `None` for unordered operands, such as a floating-point NaN.
    pub fn compare(
        &mut self,
        site: &str,
        operator: Comparison,
        ordering: Option<Ordering>,
    ) -> bool {
        self.choose(
            site,
            operator.matches(ordering),
            operator.alternate().matches(ordering),
        )
    }

    pub fn count(&self, site: &str) -> Option<SiteCount> {
        self.counts.get(site).copied()
    }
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
