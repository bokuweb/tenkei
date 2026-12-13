module contention {
  var command: { kind: str, ids: List[str] }
  var observation: { accepted: int, soldOut: int, replayed: int, remaining: int }

  action init = all {
    command' = { kind: "open", ids: [] },
    observation' = { accepted: 0, soldOut: 0, replayed: 0, remaining: 2 },
  }

  action contend = all {
    command' = { kind: "order", ids: ["a", "b", "c"] },
    observation' = { accepted: 2, soldOut: 1, replayed: 0, remaining: 0 },
  }

  action retry = all {
    command' = { kind: "order", ids: ["a", "b", "c"] },
    observation' = { accepted: 0, soldOut: 1, replayed: 2, remaining: 0 },
  }

  run capacityTest = init.then(contend).then(retry)
}
