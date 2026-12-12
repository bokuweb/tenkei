use serde::{Deserialize, Deserializer, Serialize, de};

pub const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn safe_integer<E: de::Error>(n: u64) -> Result<u64, E> {
    if n > MAX_SAFE_INTEGER {
        return Err(E::custom("integer outside JavaScript safe range"));
    }
    Ok(n)
}

fn number<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    safe_integer(u64::deserialize(d)?)
}

fn receipt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Option::<u64>::deserialize(d)?.map(safe_integer).transpose()
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub status: u16,
    pub code: String,
    #[serde(deserialize_with = "receipt")]
    pub response_revision: Option<u64>,
    #[serde(deserialize_with = "number")]
    pub revision: u64,
    #[serde(deserialize_with = "number")]
    pub version: u64,
    pub name: String,
    #[serde(deserialize_with = "number")]
    pub audit_count: u64,
}
