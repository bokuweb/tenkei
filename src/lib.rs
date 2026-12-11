use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const LAW: &str = "playbook.replay_requires_current_access";

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub status: u16,
    pub code: String,
    pub response_revision: Option<u64>,
    pub revision: u64,
    pub version: u64,
    pub name: String,
    pub audit_count: u64,
}

#[derive(Debug, Serialize)]
pub struct Mismatch {
    pub law: &'static str,
    pub step: usize,
    pub field: &'static str,
    pub expected: Value,
    pub actual: Value,
}

pub fn compare(expected: &[Observation], actual: &[Observation]) -> Result<(), Mismatch> {
    for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
        macro_rules! check {
            ($field:ident, $name:literal) => {
                if expected.$field != actual.$field {
                    return Err(Mismatch {
                        law: LAW,
                        step: index,
                        field: $name,
                        expected: json!(expected.$field),
                        actual: json!(actual.$field),
                    });
                }
            };
        }
        check!(status, "status");
        check!(code, "code");
        check!(response_revision, "responseRevision");
        check!(revision, "revision");
        check!(version, "version");
        check!(name, "name");
        check!(audit_count, "auditCount");
    }

    if expected.len() != actual.len() {
        return Err(Mismatch {
            law: LAW,
            step: expected.len().min(actual.len()),
            field: "length",
            expected: json!(expected.len()),
            actual: json!(actual.len()),
        });
    }
    Ok(())
}
