module stock {
  var command: str
  var observation: { remaining: int, accepted: bool }
  var sold: int

  action init = all {
    command' = "start",
    observation' = { remaining: 1, accepted: true },
    sold' = 0,
  }

  action reserve = {
    val reply = if (observation.remaining > 0)
      { remaining: observation.remaining - 1, accepted: true }
    else { remaining: 0, accepted: false }
    all {
      command' = "reserve",
      observation' = reply,
      sold' = if (reply.accepted) sold + 1 else sold,
    }
  }

  val noOversell = all {
    sold <= 1,
    observation.remaining >= 0,
    sold + observation.remaining == 1,
  }

  run reserveTest = init.then(reserve).then(reserve)
    .expect(observation == { remaining: 0, accepted: false })
}
