module todo {
  type AddRequest = { id: int, title: str }
  type Command = Start | Add(AddRequest) | Toggle(int) | Remove(int)
  type Todo = { id: int, title: str, done: bool }
  type Observation = { status: str, todos: List[Todo] }

  var command: Command
  var observation: Observation

  pure def result(status: str, todos: List[Todo]): Observation =
    { status: status, todos: todos }

  pure def hasId(todos: List[Todo], id: int): bool =
    todos.indices().exists(index => todos[index].id == id)

  action init = all {
    command' = Start,
    observation' = result("ready", List()),
  }

  action add(request: AddRequest): bool = {
    val todos = observation.todos
    all {
      command' = Add(request),
      observation' =
        if (hasId(todos, request.id)) result("duplicate", todos)
        else result("added", todos.append({ id: request.id, title: request.title, done: false })),
    }
  }

  action toggle(id: int): bool = {
    val todos = observation.todos
    all {
      command' = Toggle(id),
      observation' =
        if (hasId(todos, id))
          result("toggled", todos.foldl(List(), (updated, entry) =>
            updated.append(if (entry.id == id) { ...entry, done: not(entry.done) } else entry)))
        else result("missing", todos),
    }
  }

  action remove(id: int): bool = {
    val todos = observation.todos
    all {
      command' = Remove(id),
      observation' =
        if (hasId(todos, id)) result("removed", todos.select(entry => entry.id != id))
        else result("missing", todos),
    }
  }

  action step = {
    nondet id = Set(1, 2, 3).oneOf()
    nondet title = Set("Write tests", "Review changes").oneOf()
    any {
      add({ id: id, title: title }),
      toggle(id),
      remove(id),
    }
  }

  val uniqueIds = {
    val todos = observation.todos
    todos.indices().map(index => todos[index].id).size() == todos.length()
  }

  run todoLifecycleTest = init
    .expect(observation == result("ready", List()))
    .then(add({ id: 1, title: "Write tests" }))
    .expect(observation == result("added", List({ id: 1, title: "Write tests", done: false })))
    .then(toggle(1))
    .expect(observation == result("toggled", List({ id: 1, title: "Write tests", done: true })))
    .then(add({ id: 1, title: "Duplicate" }))
    .expect(observation == result("duplicate", List({ id: 1, title: "Write tests", done: true })))
    .then(remove(1))
    .expect(observation == result("removed", List()))
    .then(toggle(1))
    .expect(observation == result("missing", List()))
}
