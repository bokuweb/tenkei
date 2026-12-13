use serde::{Deserialize, Serialize};
use std::fmt;

use crate::registry::HistoryRoute;

mod observation;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use observation::write_capture_record;

pub use observation::{OBSERVATION_CAPTURE_ENV, ObservationEvidence, ObservationRoute};

pub const VIOLATION_PREFIX: &str = "TENKEI_ORACLE_VIOLATION ";

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LawEvidence {
    pub law: String,
    pub checkpoint: String,
    pub path: String,
}

impl fmt::Display for LawEvidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        write!(formatter, "{VIOLATION_PREFIX}{json}")
    }
}

/// The route and verdict are emitted together so output from another test cannot
/// change the attribution.
pub const ROUTED_VIOLATION_PREFIX: &str = "TENKEI_ORACLE_ROUTED_VIOLATION ";

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Behavior,
    ReachAgreement,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoutedLawEvidence {
    pub test: String,
    pub route: HistoryRoute,
    pub kind: EvidenceKind,
    pub witness: LawEvidence,
}

impl RoutedLawEvidence {
    pub fn parse_line(line: &str) -> Result<Option<Self>, serde_json::Error> {
        line.trim()
            .strip_prefix(ROUTED_VIOLATION_PREFIX)
            .map(|payload| {
                let record: Self = serde_json::from_str(payload)?;
                if !record.is_well_formed() {
                    return Err(serde::de::Error::custom(
                        "routed oracle evidence needs a test, identifiable route, law, and checkpoint",
                    ));
                }
                Ok(record)
            })
            .transpose()
    }

    fn is_well_formed(&self) -> bool {
        let identified_route = match &self.route {
            HistoryRoute::Constructed { name }
            | HistoryRoute::Calibration { name }
            | HistoryRoute::FixedHistory { id: name } => !name.trim().is_empty(),
            _ => true,
        };
        identified_route
            && !self.test.trim().is_empty()
            && !self.witness.law.trim().is_empty()
            && !self.witness.checkpoint.trim().is_empty()
    }

    pub fn supports_reproducible_detection(&self, law: &str) -> bool {
        self.is_well_formed()
            && self.kind == EvidenceKind::Behavior
            && self.witness.law == law
            && self.route.is_reproducible()
    }
}

impl fmt::Display for RoutedLawEvidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        write!(formatter, "{ROUTED_VIOLATION_PREFIX}{json}")
    }
}
