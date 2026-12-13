use std::{collections::BTreeMap, error::Error, fmt};

use serde::{Deserialize, Serialize, Serializer};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Law {
    pub id: String,
    pub statement: String,
    pub authority: String,
    pub limits: String,
    pub owns: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(try_from = "Manifest")]
pub struct Registry {
    laws: BTreeMap<String, Law>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    laws: Vec<Law>,
}

impl TryFrom<Manifest> for Registry {
    type Error = RegistryError;

    fn try_from(manifest: Manifest) -> Result<Self, Self::Error> {
        let mut registry = Self::default();
        for law in manifest.laws {
            registry.register(law)?;
        }
        Ok(registry)
    }
}

impl Serialize for Registry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct ManifestRef<'a> {
            laws: Vec<&'a Law>,
        }

        ManifestRef {
            laws: self.laws().collect(),
        }
        .serialize(serializer)
    }
}

impl Registry {
    pub fn register(&mut self, mut law: Law) -> Result<(), RegistryError> {
        for (field, value) in [
            ("id", &law.id),
            ("statement", &law.statement),
            ("authority", &law.authority),
            ("limits", &law.limits),
        ] {
            if value.trim().is_empty() {
                return Err(RegistryError::BlankField {
                    field,
                    id: law.id.clone(),
                });
            }
        }
        if law.owns.is_empty() {
            return Err(RegistryError::EmptyOwnership { id: law.id });
        }
        if let Some(selector) = law.owns.iter().find(|entry| !valid_selector(entry)) {
            return Err(RegistryError::InvalidSelector {
                id: law.id,
                selector: selector.clone(),
            });
        }
        if self.laws.contains_key(&law.id) {
            return Err(RegistryError::DuplicateId { id: law.id });
        }
        law.owns.sort();
        law.owns.dedup();
        self.laws.insert(law.id.clone(), law);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<&Law, RegistryError> {
        self.laws
            .get(id)
            .ok_or_else(|| RegistryError::UnknownId { id: id.to_owned() })
    }

    pub fn laws(&self) -> impl Iterator<Item = &Law> {
        self.laws.values()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RegistryError {
    BlankField { field: &'static str, id: String },
    EmptyOwnership { id: String },
    InvalidSelector { id: String, selector: String },
    DuplicateId { id: String },
    UnknownId { id: String },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlankField { field, id } => write!(f, "law {id:?} needs a nonblank {field}"),
            Self::EmptyOwnership { id } => write!(f, "law {id:?} needs at least one owned source"),
            Self::InvalidSelector { id, selector } => {
                write!(f, "law {id:?} has invalid source selector {selector:?}")
            }
            Self::DuplicateId { id } => write!(f, "law {id:?} is already registered"),
            Self::UnknownId { id } => write!(f, "unknown law {id:?}"),
        }
    }
}

impl Error for RegistryError {}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Ord, PartialOrd)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryRoute {
    Constructed { name: String },
    FixedHistory { id: String },
    FixedSeed { seed: u64 },
    EnumeratedCase { index: usize },
    UnpinnedRandom { observed_seed: u64 },
    Calibration { name: String },
}

impl HistoryRoute {
    pub fn is_reproducible(&self) -> bool {
        match self {
            Self::Constructed { name } | Self::FixedHistory { id: name } => !name.trim().is_empty(),
            Self::FixedSeed { .. } | Self::EnumeratedCase { .. } => true,
            Self::UnpinnedRandom { .. } | Self::Calibration { .. } => false,
        }
    }
}

fn valid_selector(selector: &str) -> bool {
    let (path, symbol) = selector
        .split_once('#')
        .map_or((selector, None), |(path, symbol)| (path, Some(symbol)));

    let valid_path = !path.contains(['*', '?', '[', ']', '{', '}', '\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part == part.trim() && !part.ends_with('.'));

    valid_path && symbol.is_none_or(valid_symbol)
}

fn valid_symbol(symbol: &str) -> bool {
    symbol.replace("::", ".").split('.').all(|part| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|ch| ch.is_alphabetic() || matches!(ch, '_' | '$'))
            && chars.all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$'))
    })
}

/// Declare a libtest test and the metadata that `tenkei gap --discover-laws` reads.
///
/// Put this invocation at module scope in a Cargo library or integration test.
/// The metadata is read from source, and the function is compiled as a normal
/// Rust test, so it also runs under `cargo test`.
#[macro_export]
macro_rules! oracle_test {
    (
        id: $id:literal,
        statement: $statement:literal,
        authority: $authority:literal,
        limits: $limits:literal,
        owns: [$($owned:literal),+ $(,)?],
        fn $name:ident() $(-> $output:ty)? $body:block
    ) => {
        #[test]
        fn $name() $(-> $output)? {
            let _: (&str, &str, &str, &str, &[&str]) =
                ($id, $statement, $authority, $limits, &[$($owned),+]);
            #[cfg(not(target_arch = "wasm32"))]
            if ::std::env::var_os("TENKEI_REGISTRATION_DIR").is_some() {
                $crate::registry::emit_registration(
                    env!("CARGO_PKG_NAME"), module_path!(), stringify!($name),
                    $crate::registry::Law {
                        id: $id.into(), statement: $statement.into(),
                        authority: $authority.into(), limits: $limits.into(),
                        owns: vec![$($owned.into()),+],
                    },
                );
            }
            $body
        }
    };
}

#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub fn emit_registration(package: &str, module: &str, name: &str, law: Law) {
    let Some(directory) = std::env::var_os("TENKEI_REGISTRATION_DIR") else {
        return;
    };
    let test = match module.split_once("::") {
        Some((_, path)) => format!("{path}::{name}"),
        None => name.to_owned(),
    };
    let record = serde_json::json!({"package": package, "test": test, "law": law});
    let file = tempfile::NamedTempFile::new_in(directory).expect("create law registration");
    serde_json::to_writer(&file, &record).expect("write law registration");
    file.keep().expect("retain law registration");
}
