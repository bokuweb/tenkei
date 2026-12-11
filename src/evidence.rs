use serde::{Deserialize, Serialize};
use std::fmt;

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
