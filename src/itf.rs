use serde::{Deserialize, Deserializer, de};

use tenkei::Observation;

#[derive(Deserialize)]
pub(crate) struct Trace {
    #[serde(rename = "#meta")]
    pub(crate) meta: Metadata,
    pub(crate) states: Vec<State>,
}

#[derive(Deserialize)]
pub(crate) struct Metadata {
    pub(crate) format: String,
    pub(crate) status: String,
}

#[derive(Deserialize)]
pub(crate) struct State {
    pub(crate) command: Command,
    pub(crate) observation: ItfObservation,
}

#[derive(Deserialize)]
#[serde(tag = "tag")]
pub(crate) enum Command {
    Start {
        #[serde(rename = "value")]
        _value: Unit,
    },
    Save {
        value: SaveRequest,
    },
    Revoke {
        #[serde(rename = "value")]
        _value: Unit,
    },
}

#[derive(Deserialize)]
pub(crate) struct Unit {
    #[serde(rename = "#tup")]
    _tuple: [(); 0],
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveRequest {
    pub(crate) operation_id: String,
    #[serde(deserialize_with = "itf_integer")]
    pub(crate) expected_revision: u64,
    pub(crate) name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ItfObservation {
    #[serde(deserialize_with = "itf_integer")]
    status: u16,
    code: String,
    response: Response,
    #[serde(deserialize_with = "itf_integer")]
    revision: u64,
    #[serde(deserialize_with = "itf_integer")]
    version: u64,
    name: String,
    #[serde(deserialize_with = "itf_integer")]
    audit_count: u64,
}

#[derive(Deserialize)]
#[serde(tag = "tag")]
enum Response {
    NoReceipt {
        #[serde(rename = "value")]
        _value: Unit,
    },
    ReceiptRevision {
        #[serde(deserialize_with = "itf_integer")]
        value: u64,
    },
}

impl From<ItfObservation> for Observation {
    fn from(value: ItfObservation) -> Self {
        Self {
            status: value.status,
            code: value.code,
            response_revision: match value.response {
                Response::NoReceipt { .. } => None,
                Response::ReceiptRevision { value } => Some(value),
            },
            revision: value.revision,
            version: value.version,
            name: value.name,
            audit_count: value.audit_count,
        }
    }
}

fn itf_integer<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    #[derive(Deserialize)]
    struct Integer {
        #[serde(rename = "#bigint")]
        digits: String,
    }

    let encoded = Integer::deserialize(deserializer)?;
    let value: u64 = encoded.digits.parse().map_err(de::Error::custom)?;
    if encoded.digits != value.to_string() || value > 9_007_199_254_740_991 {
        return Err(de::Error::custom(
            "expected a safe, nonnegative ITF integer",
        ));
    }
    T::try_from(value).map_err(|_| de::Error::custom("integer is outside the field range"))
}
