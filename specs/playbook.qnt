module playbook {
  type SaveRequest = { operationId: str, expectedRevision: int, name: str }
  type Command = Start | Save(SaveRequest) | Revoke
  type Head = { name: str, revision: int, version: int }
  type SaveResponse = NoReceipt | ReceiptRevision(int)
  type Observation = { status: int, code: str, response: SaveResponse, name: str,
    revision: int, version: int, auditCount: int }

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

  action init = all {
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
      canSave' = canSave,
      current' = published,
      receipts' = if (outcome.publish) receipts.put(req.operationId, (req, outcome.response)) else receipts,
      auditCount' = events,
      command' = Save(req),
      observation' = observe(outcome.status, outcome.code, response, published, events),
    }
  }

  action revoke = all {
    canSave' = false,
    current' = current,
    receipts' = receipts,
    auditCount' = auditCount,
    command' = Revoke,
    observation' = observe(204, "", NoReceipt, current, auditCount),
  }

  run revokedReplayTest = init
    .then(save(edit))
    .expect(observation == observe(200, "", ReceiptRevision(2), { name: "Updated", revision: 2, version: 2 }, 1))
    .then(revoke)
    .then(save(edit))
    .expect(observation == observe(403, "FORBIDDEN", NoReceipt, { name: "Updated", revision: 2, version: 2 }, 1))

  run authorizedReplayTest = init
    .then(save(edit))
    .then(save({ operationId: "save-2", expectedRevision: 2, name: "Later" }))
    .then(save(edit))
    .expect(observation == observe(200, "", ReceiptRevision(2), { name: "Later", revision: 3, version: 3 }, 2))
}
