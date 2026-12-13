module booking {
  var pending: Set[str]
  var command: { kind: str, guest: str }
  var observation: { status: str, owner: str }

  action init = all {
    pending' = Set(),
    command' = { kind: "open", guest: "" },
    observation' = { status: "ready", owner: "" },
  }

  action request(guest: str): bool = all {
    pending' = pending.union(Set(guest)),
    command' = { kind: "request", guest: guest },
    observation' = { status: "pending", owner: observation.owner },
  }

  action authorize(guest: str): bool = all {
    pending.contains(guest),
    pending' = pending.exclude(Set(guest)),
    command' = { kind: "authorize", guest: guest },
    observation' = if (observation.owner == "")
      { status: "reserved", owner: guest }
      else { status: "busy", owner: observation.owner },
  }

  action cancel(guest: str): bool = all {
    pending' = pending,
    command' = { kind: "cancel", guest: guest },
    observation' = if (observation.owner == guest)
      { status: "cancelled", owner: "" }
      else { status: "denied", owner: observation.owner },
  }

  run firstTest = init.then(request("A")).then(request("B"))
    .then(authorize("A")).then(authorize("B"))
    .expect(observation == { status: "busy", owner: "A" })
    .then(cancel("B")).then(cancel("A"))
    .then(request("B")).then(authorize("B"))
    .expect(observation == { status: "reserved", owner: "B" })

  run secondTest = init.then(request("A")).then(request("B"))
    .then(authorize("B")).then(authorize("A"))
    .expect(observation == { status: "busy", owner: "B" })
    .then(cancel("A")).then(cancel("B"))
    .expect(observation == { status: "cancelled", owner: "" })
}
