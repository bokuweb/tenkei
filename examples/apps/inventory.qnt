module inventory {
  var orders: Set[str]
  var command: { kind: str, id: str }
  var observation: { status: str, remaining: int }

  action init = all {
    orders' = Set(),
    command' = { kind: "open", id: "" },
    observation' = { status: "ready", remaining: 2 },
  }

  action order(id: str): bool = {
    val status = if (orders.contains(id)) "replayed" else if (orders.size() == 2) "soldOut" else "accepted"
    val accepted = if (status == "accepted") orders.union(Set(id)) else orders
    all {
      orders' = accepted,
      command' = { kind: "order", id: id },
      observation' = { status: status, remaining: 2 - accepted.size() },
    }
  }

  action reopen = all {
    orders' = orders,
    command' = { kind: "open", id: "" },
    observation' = { status: "ready", remaining: 2 - orders.size() },
  }

  run orderTest = init
    .then(order("A"))
    .then(reopen)
    .then(order("A"))
    .expect(observation == { status: "replayed", remaining: 1 })
    .then(order("B"))
    .then(order("C"))
    .expect(observation == { status: "soldOut", remaining: 0 })
    .then(order("B"))
    .expect(observation == { status: "replayed", remaining: 0 })
}
