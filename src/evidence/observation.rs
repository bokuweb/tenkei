use serde::{Deserialize, Serialize, ser::Error as _};
use sha2::{Digest, Sha256};

use crate::registry::HistoryRoute;

/// Path assigned to an opted-in authored mutation test by Tenkei.
pub const OBSERVATION_CAPTURE_ENV: &str = "TENKEI_ORACLE_OBSERVATIONS_FILE";

// SHA-256 of the serialized empty observation trace `[]`.
const EMPTY_TRACE_DIGEST: &str = "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945";

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationRoute {
    pub law: String,
    pub test: String,
    pub route: HistoryRoute,
}

impl ObservationRoute {
    fn is_reproducible(&self) -> bool {
        !self.law.trim().is_empty() && !self.test.trim().is_empty() && self.route.is_reproducible()
    }
}

/// One digest of a test's ordered, complete observation trace.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationEvidence {
    key: ObservationRoute,
    digest: String,
}

impl ObservationEvidence {
    pub fn new(
        key: ObservationRoute,
        observations: &[serde_json::Value],
    ) -> serde_json::Result<Self> {
        if observations.is_empty() {
            return Err(serde_json::Error::custom(
                "observation evidence needs a nonempty trace",
            ));
        }
        if !key.is_reproducible() {
            return Err(serde_json::Error::custom(
                "observation evidence needs a named law, test, and reproducible history route",
            ));
        }
        let mut observations = observations.to_vec();
        // Dependency feature unification may enable serde_json's insertion order.
        // Keep object keys canonical while preserving the sequence of observations.
        for value in &mut observations {
            value.sort_all_objects();
        }
        let encoded = serde_json::to_vec(&observations)?;
        Ok(Self {
            key,
            digest: format!("{:x}", Sha256::digest(encoded)),
        })
    }

    pub fn key(&self) -> &ObservationRoute {
        &self.key
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn into_parts(self) -> (ObservationRoute, String) {
        (self.key, self.digest)
    }

    pub fn is_valid(&self) -> bool {
        self.key.is_reproducible()
            && self.digest.len() == 64
            && self.digest != EMPTY_TRACE_DIGEST
            && self
                .digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    }

    /// Append the digest without writing observation values to the capture file.
    /// Does nothing when the test command runs outside an observation capture.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn append_to_capture(&self) -> std::io::Result<()> {
        use std::{env, io};

        let Some(path) = env::var_os(OBSERVATION_CAPTURE_ENV) else {
            return Ok(());
        };
        if !self.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid observation evidence",
            ));
        }
        write_capture_record(path, self)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_capture_record(
    path: std::ffi::OsString,
    record: &impl Serialize,
) -> std::io::Result<()> {
    use std::{fs::OpenOptions, io::Write as _};

    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}
