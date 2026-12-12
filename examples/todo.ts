import type { Json } from "../ts/index.ts";

type Todo = { id: number; title: string; done: boolean };
type Command =
  | { tag: "Start" }
  | { tag: "Add"; id: number; title: string }
  | { tag: "Toggle" | "Remove"; id: number };

function isId(value: Json | undefined): value is number {
  return typeof value === "number" && Number.isSafeInteger(value);
}

export function decodeTodoCommand(command: Json): Command {
  if (command === null || typeof command !== "object" || Array.isArray(command)) {
    throw new TodoCommandError("shape");
  }
  const { tag, value } = command;
  if (tag === "Start" && Array.isArray(value) && value.length === 0) {
    return { tag };
  }
  if ((tag === "Toggle" || tag === "Remove") && isId(value)) {
    return { tag, id: value };
  }
  if (tag === "Add" && value && typeof value === "object" && !Array.isArray(value)
      && isId(value.id) && typeof value.title === "string") {
    return { tag, id: value.id, title: value.title };
  }
  throw new TodoCommandError("payload");
}

export class TodoApp {
  #todos: Todo[] = [];
  readonly #allowDuplicate: boolean;

  constructor(allowDuplicate = false) {
    this.#allowDuplicate = allowDuplicate;
  }

  dispatch(raw: Json, duplicate?: (present: boolean) => boolean): Json {
    const command = decodeTodoCommand(raw);
    switch (command.tag) {
      case "Start":
        this.#todos = [];
        return this.#view("ready");
      case "Add": {
        if (!this.#allowDuplicate) {
          const present = this.#todos.some(({ id }) => id === command.id);
          if (duplicate?.(present) ?? present) {
            return this.#view("duplicate");
          }
        }
        this.#todos.push({ id: command.id, title: command.title, done: false });
        return this.#view("added");
      }
      case "Toggle": {
        const todo = this.#todos.find(({ id }) => id === command.id);
        if (!todo) return this.#view("missing");
        todo.done = !todo.done;
        return this.#view("toggled");
      }
      case "Remove": {
        const index = this.#todos.findIndex(({ id }) => id === command.id);
        if (index < 0) return this.#view("missing");
        this.#todos.splice(index, 1);
        return this.#view("removed");
      }
    }
  }

  #view(status: string): Json {
    return { status, todos: this.#todos.map((todo) => ({ ...todo })) };
  }
}

export class TodoCommandError extends Error {
  readonly kind: "shape" | "payload";

  constructor(kind: "shape" | "payload") {
    super(kind === "shape" ? "Expected a Todo command" : "Invalid Todo command");
    this.kind = kind;
  }
}
