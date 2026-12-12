module stock {
  var command: str
  var observation: { remaining: int, accepted: bool }

  action init = all {
    command' = "start",
    observation' = { remaining: 1, accepted: true },
  }

  action reserve = all {
    command' = "reserve",
    observation' = if (observation.remaining > 0)
      { remaining: observation.remaining - 1, accepted: true }
    else { remaining: 0, accepted: false },
  }

  run reserveTest = init.then(reserve).then(reserve)
    .expect(observation == { remaining: 0, accepted: false })
}
