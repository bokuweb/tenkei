module todo_view {
  type Todo = { id: int, title: str, done: bool }
  type Observation = { status: str, todos: List[Todo] }

  pure def result(status: str, todos: List[Todo]): Observation =
    { status: status, todos: todos }
}
