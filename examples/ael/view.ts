type Todo = { id: number; title: string; done: boolean };

export function renderTodos(todos: Todo[]): string {
  return todos.map(({ title, done }) => `${done ? "[x]" : "[ ]"} ${title}`).join("\n");
}
