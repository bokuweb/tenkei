use std::collections::HashMap;

use crate::observation::Observation;

use crate::itf::SaveRequest;

pub(crate) struct Playbook {
    can_save: bool,
    allow_revoked_replay: bool,
    revision: u64,
    version: u64,
    name: String,
    audit_count: u64,
    receipts: HashMap<String, (SaveRequest, u64)>,
}

impl Playbook {
    pub(crate) fn new(allow_revoked_replay: bool) -> Self {
        Self {
            can_save: true,
            allow_revoked_replay,
            revision: 1,
            version: 1,
            name: "Initial".into(),
            audit_count: 0,
            receipts: HashMap::new(),
        }
    }

    pub(crate) fn initial_observation(&self) -> Observation {
        self.observe(0, "", None)
    }

    pub(crate) fn save(&mut self, request: SaveRequest) -> Observation {
        let receipt = self.receipts.get(&request.operation_id);
        if !(self.can_save || (self.allow_revoked_replay && receipt.is_some())) {
            return self.observe(403, "FORBIDDEN", None);
        }
        if let Some((accepted, revision)) = receipt {
            return if accepted == &request {
                self.observe(200, "", Some(*revision))
            } else {
                self.observe(409, "OPERATION_MISMATCH", None)
            };
        }
        if request.expected_revision != self.revision {
            return self.observe(409, "CONFLICT", None);
        }

        if self.name != request.name {
            self.name.clone_from(&request.name);
            self.revision += 1;
            self.version += 1;
        }
        self.audit_count += 1;
        self.receipts
            .insert(request.operation_id.clone(), (request, self.revision));
        self.observe(200, "", Some(self.revision))
    }

    pub(crate) fn revoke(&mut self) -> Observation {
        self.can_save = false;
        self.observe(204, "", None)
    }

    fn observe(&self, status: u16, code: &str, response_revision: Option<u64>) -> Observation {
        Observation {
            status,
            code: code.into(),
            response_revision,
            revision: self.revision,
            version: self.version,
            name: self.name.clone(),
            audit_count: self.audit_count,
        }
    }
}
