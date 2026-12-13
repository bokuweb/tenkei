module approval {
  var command: { kind: str, actor: str }
  var observation: { state: str, status: str, events: int }

  pure val reviewers = Set("author", "manager")

  action init = all {
    command' = { kind: "open", actor: "" },
    observation' = { state: "draft", status: "ready", events: 0 },
  }

  action applyStep(kind: str, actor: str): bool = {
    val submit = kind == "submit" and actor == "author" and observation.state == "draft"
    val review = kind == "approve" and reviewers.contains(actor) and actor != "author" and observation.state == "pending"
    all {
      command' = { kind: kind, actor: actor },
      observation' =
        if (submit) { state: "pending", status: "ok", events: observation.events + 1 }
        else if (review) { state: "approved", status: "ok", events: observation.events + 1 }
        else { ...observation, status: "denied" },
    }
  }

  run separationTest = init
    .then(applyStep("approve", "manager"))
    .then(applyStep("submit", "author"))
    .then(applyStep("approve", "author"))
    .expect(observation == { state: "pending", status: "denied", events: 1 })
    .then(applyStep("approve", "guest"))
    .then(applyStep("approve", "manager"))
    .then(applyStep("approve", "manager"))
    .then(applyStep("submit", "author"))
    .expect(observation == { state: "approved", status: "denied", events: 2 })
}
