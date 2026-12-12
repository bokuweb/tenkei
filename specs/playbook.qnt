module playbook {
  type SaveRequest = { operationId: str, expectedRevision: int, name: str }
  type Command = Start | Save(SaveRequest) | Revoke
  type Head = { name: str, revision: int, version: int }
  type SaveResponse = NoReceipt | ReceiptRevision(int)
  type Observation = { status: int, code: str, response: SaveResponse, name: str,
    revision: int, version: int, auditCount: int }

  var law: str
  var canSave: bool
  var current: Head
  var receipts: str -> (SaveRequest, Head)
  var auditCount: int
  var command: Command
  var observation: Observation

  pure val initial: Head = { name: "Initial", revision: 1, version: 1 }
  pure val edit: SaveRequest = { operationId: "save-1", expectedRevision: 1, name: "Updated" }

  pure def observe(status: int, code: str, response: SaveResponse, view: Head, events: int): Observation =
    { status: status, code: code, response: response, name: view.name, revision: view.revision,
      version: view.version, auditCount: events }

  action init(rule: str): bool = all {
    law' = rule,
    canSave' = true,
    current' = initial,
    receipts' = Map(),
    auditCount' = 0,
    command' = Start,
    observation' = observe(0, "", NoReceipt, initial, 0),
  }

  action save(req: SaveRequest): bool = {
    val outcome =
      if (not(canSave)) { status: 403, code: "FORBIDDEN", response: current, publish: false }
      else if (receipts.keys().contains(req.operationId)) {
        val saved = receipts.get(req.operationId)
        if (saved._1 == req) { status: 200, code: "", response: saved._2, publish: false }
        else { status: 409, code: "OPERATION_MISMATCH", response: current, publish: false }
      }
      else if (req.expectedRevision != current.revision)
        { status: 409, code: "CONFLICT", response: current, publish: false }
      else {
        val updatedHead =
          if (req.name == current.name) current
          else { name: req.name, revision: current.revision + 1, version: current.version + 1 }
        { status: 200, code: "", response: updatedHead, publish: true }
      }
    val events = auditCount + (if (outcome.publish) 1 else 0)
    val published = if (outcome.publish) outcome.response else current
    val response = if (outcome.status == 200) ReceiptRevision(outcome.response.revision) else NoReceipt
    all {
      law' = law,
      canSave' = canSave,
      current' = published,
      receipts' = if (outcome.publish) receipts.put(req.operationId, (req, outcome.response)) else receipts,
      auditCount' = events,
      command' = Save(req),
      observation' = observe(outcome.status, outcome.code, response, published, events),
    }
  }

  action revoke = all {
    law' = law,
    canSave' = false,
    current' = current,
    receipts' = receipts,
    auditCount' = auditCount,
    command' = Revoke,
    observation' = observe(204, "", NoReceipt, current, auditCount),
  }

  action explore = init("playbook.save_sequence")

  action step = {
    nondet id = Set("a", "b", "c", "d", "e").oneOf()
    nondet title = Set("Initial", "A", "更新").oneOf()
    nondet rev = Set(1, current.revision, current.revision + 1).oneOf()
    nondet choice = 1.to(12).oneOf()
    if (choice == 1) revoke
    else if (choice <= 4 and receipts.keys().contains(id)) save(receipts.get(id)._1)
    else save({ operationId: id, name: title, expectedRevision: rev })
  }

  val consistent = and {
    auditCount == receipts.keys().size(),
    current.revision == current.version,
    current.revision <= auditCount + 1,
    canSave or observation.status == 204 or observation.status == 403,
    observation.status == 200 or observation.response == NoReceipt,
  }

  run revokedReplayTest = init("playbook.replay_requires_current_access")
    .then(save(edit))
    .expect(observation == observe(200, "", ReceiptRevision(2), { name: "Updated", revision: 2, version: 2 }, 1))
    .then(revoke)
    .then(save(edit))
    .expect(observation == observe(403, "FORBIDDEN", NoReceipt, { name: "Updated", revision: 2, version: 2 }, 1))

  run authorizedReplayTest = init("playbook.replay_returns_original_receipt")
    .then(save(edit))
    .then(save({ operationId: "save-2", expectedRevision: 2, name: "Later" }))
    .then(save(edit))
    .expect(observation == observe(200, "", ReceiptRevision(2), { name: "Later", revision: 3, version: 3 }, 2))

  run operationMismatchTest = init("playbook.operation_id_binds_request")
    .then(save(edit))
    .then(save({ operationId: "save-1", expectedRevision: 1, name: "Other" }))
    .expect(observation == observe(409, "OPERATION_MISMATCH", NoReceipt,
      { name: "Updated", revision: 2, version: 2 }, 1))
    .then(save({ operationId: "save-1", expectedRevision: 2, name: "Updated" }))
    .expect(observation == observe(409, "OPERATION_MISMATCH", NoReceipt,
      { name: "Updated", revision: 2, version: 2 }, 1))
    .then(save(edit))
    .expect(observation == observe(200, "", ReceiptRevision(2),
      { name: "Updated", revision: 2, version: 2 }, 1))

  run conflictTest = init("playbook.conflict_does_not_consume_id")
    .then(save(edit))
    .then(save({ operationId: "save-2", expectedRevision: 1, name: "Later" }))
    .expect(observation == observe(409, "CONFLICT", NoReceipt,
      { name: "Updated", revision: 2, version: 2 }, 1))
    .then(save({ operationId: "save-2", expectedRevision: 2, name: "Later" }))
    .expect(observation == observe(200, "", ReceiptRevision(3),
      { name: "Later", revision: 3, version: 3 }, 2))

  run unchangedTest = init("playbook.unchanged_save_audited_once")
    .then(save({ operationId: "same", expectedRevision: 1, name: "Initial" }))
    .expect(observation == observe(200, "", ReceiptRevision(1), initial, 1))
    .then(save({ operationId: "same", expectedRevision: 1, name: "Initial" }))
    .expect(observation == observe(200, "", ReceiptRevision(1), initial, 1))

  run revokedSaveTest = init("playbook.revocation_precedes_conflict")
    .then(revoke)
    .then(revoke)
    .expect(observation == observe(204, "", NoReceipt, initial, 0))
    .then(save(edit))
    .expect(observation == observe(403, "FORBIDDEN", NoReceipt, initial, 0))
    .then(save({ operationId: "other", expectedRevision: 0, name: "Other" }))
    .expect(observation == observe(403, "FORBIDDEN", NoReceipt, initial, 0))
}
