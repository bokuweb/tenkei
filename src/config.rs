//! Validate run settings and select one replay without reading the environment during import.

use std::{collections::BTreeSet, error::Error, fmt};

use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    prefix: String,
    registry: Option<BTreeSet<String>>,
    retired: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            prefix: "ORACLE".to_owned(),
            registry: None,
            retired: Vec::new(),
        }
    }
}

impl Settings {
    /// Configure the environment prefix and optional allowlist of property IDs.
    pub fn new(
        prefix: impl Into<String>,
        registry: Option<&[&str]>,
        retired: &[&str],
    ) -> Result<Self, ConfigError> {
        let prefix = prefix.into();
        let mut name = prefix.bytes();
        if !name.next().is_some_and(|byte| byte.is_ascii_uppercase())
            || !name.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(ConfigError::InvalidPrefix(prefix));
        }

        let registry = if let Some(ids) = registry {
            let mut registry = BTreeSet::new();
            for id in ids {
                if !registry.insert((*id).to_owned()) {
                    return Err(ConfigError::DuplicateProperty((*id).to_owned()));
                }
            }
            Some(registry)
        } else {
            None
        };

        Ok(Self {
            prefix,
            registry,
            retired: retired.iter().map(|name| (*name).to_owned()).collect(),
        })
    }

    pub fn variable_name(&self, setting: &str) -> String {
        format!("{}_{setting}", self.prefix)
    }

    pub fn assert_registered(&self, property: &str) -> Result<(), ConfigError> {
        if self
            .registry
            .as_ref()
            .is_some_and(|ids| !ids.contains(property))
        {
            return Err(ConfigError::UnknownProperty(property.to_owned()));
        }
        Ok(())
    }

    /// Read an explicit environment, such as data supplied by a Wasm host.
    pub fn read(
        &self,
        mut lookup: impl FnMut(&str) -> Option<String>,
    ) -> Result<RunConfig, ConfigError> {
        self.read_with(|name| Ok(lookup(name)))
    }

    fn read_with(
        &self,
        mut lookup: impl FnMut(&str) -> Result<Option<String>, ConfigError>,
    ) -> Result<RunConfig, ConfigError> {
        let mut retired = Vec::new();
        for name in &self.retired {
            if lookup(name)?.is_some() {
                retired.push(name.clone());
            }
        }
        if !retired.is_empty() {
            return Err(ConfigError::RetiredVariables(retired));
        }

        let name = |setting: &str| self.variable_name(setting);
        let requires = |setting, dependency| ConfigError::Requires {
            variable: name(setting),
            required: name(dependency),
        };
        let mut get = |setting: &str| lookup(&name(setting));
        let multiplier = match get("RUNS_MULTIPLIER")? {
            None => 1,
            Some(raw) => safe_integer(&raw)
                .filter(|&value| value > 0)
                .map(|value| value as u64)
                .ok_or_else(|| ConfigError::InvalidInteger {
                    name: name("RUNS_MULTIPLIER"),
                    positive: true,
                })?,
        };
        let calibration = get("CALIBRATION")?;
        let witness = get("REPLAY_WITNESS")?;
        let witness_mode = get("REPLAY_WITNESS_MODE")?;
        let raw_seed = get("SEED")?;
        let path = get("PATH")?;
        let property = get("PROPERTY")?;
        let unit = get("UNIT")?;
        let seed = match raw_seed {
            Some(value) => {
                Some(
                    safe_integer(&value).ok_or_else(|| ConfigError::InvalidInteger {
                        name: name("SEED"),
                        positive: false,
                    })?,
                )
            }
            None => None,
        };
        let selection = match (seed, path) {
            (None, Some(_)) => return Err(requires("PATH", "SEED")),
            (seed, None) => {
                if property.is_some() {
                    return Err(requires("PROPERTY", "PATH"));
                }
                if unit.is_some() {
                    return Err(requires("UNIT", "PROPERTY"));
                }
                Selection::Broad { seed }
            }
            (Some(seed), Some(path)) => {
                if trim(&path).is_empty() {
                    return Err(ConfigError::EmptyPath(name("PATH")));
                }
                if !path
                    .split(':')
                    .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
                {
                    return Err(ConfigError::InvalidPath(name("PATH")));
                }
                let property = property
                    .filter(|value| !trim(value).is_empty())
                    .ok_or_else(|| requires("PATH", "PROPERTY"))?;
                self.assert_registered(&property)?;
                Selection::Replay {
                    seed,
                    path,
                    property,
                    unit,
                }
            }
        };

        Ok(RunConfig {
            selection,
            multiplier,
            calibration,
            witness,
            witness_mode,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Selection {
    Broad {
        /// A fixed seed applies to every campaign without filtering properties.
        seed: Option<i64>,
    },
    Replay {
        seed: i64,
        /// The generator's recorded replay path.
        path: String,
        property: String,
        unit: Option<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RunConfig {
    pub selection: Selection,
    pub multiplier: u64,
    pub calibration: Option<String>,
    /// The configured host witness channel and mode, if a replay adapter uses them.
    pub witness: Option<String>,
    pub witness_mode: Option<String>,
}

impl RunConfig {
    pub fn campaign_seed(&self) -> Option<i64> {
        match &self.selection {
            Selection::Broad { seed } => *seed,
            Selection::Replay { seed, .. } => Some(*seed),
        }
    }

    pub fn runs(&self, base: usize) -> Result<usize, ConfigError> {
        (base as u128 * u128::from(self.multiplier))
            .try_into()
            .map_err(|_| ConfigError::RunCountOverflow)
    }

    /// A path replay selects one property. With no path every registration runs.
    pub fn selects_property(&self, properties: &[&str]) -> bool {
        match &self.selection {
            Selection::Broad { .. } => true,
            Selection::Replay { property, .. } => properties.contains(&property.as_str()),
        }
    }

    /// A path replay selects a calibration witness only for its requested fault.
    pub fn selects_calibration(&self, property: &str, fault: &str) -> bool {
        match &self.selection {
            Selection::Broad { .. } => true,
            Selection::Replay { .. } => {
                self.selects_property(&[property]) && self.calibration.as_deref() == Some(fault)
            }
        }
    }

    /// Verify that the selected property addresses a real unit in the registered generator.
    /// An empty unit list represents an enumerated source.
    pub fn validate_replay_unit(&self, property: &str, units: &[&str]) -> Result<(), ConfigError> {
        if let Selection::Replay {
            property: selected,
            unit,
            ..
        } = &self.selection
            && selected == property
        {
            let valid = match unit.as_deref() {
                Some(unit) => units.contains(&unit),
                None => units.is_empty(),
            };
            if !valid {
                return Err(ConfigError::InvalidUnit {
                    property: property.to_owned(),
                    selected: unit.clone(),
                    units: units.iter().map(|unit| (*unit).to_owned()).collect(),
                });
            }
        }
        Ok(())
    }

    pub fn selects_unit(&self, property: &str, unit: Option<&str>) -> bool {
        match &self.selection {
            Selection::Broad { .. } => true,
            Selection::Replay {
                property: selected,
                unit: selected_unit,
                ..
            } => selected == property && selected_unit.as_deref() == unit,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigError {
    InvalidPrefix(String),
    DuplicateProperty(String),
    UnknownProperty(String),
    RetiredVariables(Vec<String>),
    InvalidInteger {
        name: String,
        positive: bool,
    },
    Requires {
        variable: String,
        required: String,
    },
    EmptyPath(String),
    InvalidPath(String),
    InvalidUnit {
        property: String,
        selected: Option<String>,
        units: Vec<String>,
    },
    RunCountOverflow,
    EnvironmentEncoding(String),
    DefaultsAlreadyRead,
    ReplayAlreadySelected,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPrefix(prefix) => write!(
                f,
                "oracle environment prefix {prefix:?} must start with an uppercase letter and contain only uppercase letters, digits, and underscores"
            ),
            Self::DuplicateProperty(property) => {
                write!(f, "duplicate oracle property {property:?}")
            }
            Self::UnknownProperty(property) => write!(f, "unknown oracle property {property:?}"),
            Self::RetiredVariables(names) => write!(
                f,
                "retired oracle replay variables are set ({})",
                names.join(", ")
            ),
            Self::InvalidInteger {
                name,
                positive: false,
            } => write!(f, "{name} must be an integer"),
            Self::InvalidInteger {
                name,
                positive: true,
            } => write!(f, "{name} must be a positive integer"),
            Self::Requires { variable, required } => write!(f, "{variable} requires {required}"),
            Self::EmptyPath(name) => write!(f, "{name} must be nonempty"),
            Self::InvalidPath(name) => write!(
                f,
                "{name} must contain colon-separated nonnegative integers"
            ),
            Self::InvalidUnit {
                property,
                selected,
                units,
            } => write!(
                f,
                "invalid replay unit {selected:?} for {property:?}. Declared units are {units:?}"
            ),
            Self::RunCountOverflow => f.write_str("scaled oracle run count is out of range"),
            Self::EnvironmentEncoding(name) => write!(f, "{name} is not valid Unicode"),
            Self::DefaultsAlreadyRead => {
                f.write_str("configure custom oracle settings before reading the defaults")
            }
            Self::ReplayAlreadySelected => {
                f.write_str("the oracle replay selection has already been read")
            }
        }
    }
}

impl Error for ConfigError {}

// Match JavaScript's String.trim for environment settings.
fn trim(value: &str) -> &str {
    value.trim_matches(|c| {
        matches!(c,
            '\u{0009}'..='\u{000D}' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' |
            '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
        )
    })
}

// TanStack reads numbers through JavaScript Number and accepts safe integers.
fn safe_integer(raw: &str) -> Option<i64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    let value = trim(raw);
    let number = match value.as_bytes() {
        [
            b'0',
            radix @ (b'b' | b'B' | b'o' | b'O' | b'x' | b'X'),
            digits @ ..,
        ] => {
            let base = match radix.to_ascii_lowercase() {
                b'b' => 2,
                b'o' => 8,
                _ => 16,
            };
            if digits.is_empty() {
                return None;
            }
            digits.iter().try_fold(0.0, |number, &digit| {
                let digit = char::from(digit).to_digit(base)?;
                Some(number * f64::from(base) + f64::from(digit))
            })?
        }
        _ => value.parse::<f64>().ok()?,
    };
    (number.abs() <= MAX_SAFE_INTEGER && number.fract() == 0.0).then_some(number as i64)
}

#[cfg(not(target_arch = "wasm32"))]
mod process;

#[cfg(not(target_arch = "wasm32"))]
pub use process::{
    assert_registered_process, configure_process, process_variable_name, read_process,
};
