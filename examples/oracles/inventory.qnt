module inventory {
  var count: int
  var command: str
  var observation: int
  action init = all { count' = 1, command' = "start", observation' = 1 }
  action reserve = all {
    count' = if (count == 0) 0 else count - 1,
    observation' = if (count == 0) 0 else count - 1,
    command' = "reserve",
  }
  action release = all { count' = 1, observation' = 1, command' = "release" }
}
