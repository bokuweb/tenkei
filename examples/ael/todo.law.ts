import { readFileSync } from "node:fs";
import type { Json } from "tenkei";
import { oracleProperty, quintChecks } from "tenkei/oracles";
import { TodoApp } from "../src/todo.ts";

const id = "todo.unique_ids";

const { checks } = await quintChecks({
  id,
  source: { trace: readFileSync("specs/todo-lifecycle.itf.json", "utf8") },
  createDriver: () => {
    const app = new TodoApp();
    return (command: Json) => app.dispatch(command);
  },
});

oracleProperty({
  ...checks,
  id,
  owns: ["src/todo.ts"],
  law: {
    statement: "A duplicate Todo ID returns duplicate and preserves the Todo list.",
    authority: "specs/todo.qnt",
    limits: "A single Todo list and the checked-in Quint lifecycle.",
  },
  calibrations: [{
    name: "accepting a duplicate ID",
    law: id,
    difference: "/status",
    history: { enumerated: 0 },
    corrupt: observations => observations.map(entry => entry.checkpoint === "3"
      ? { ...entry, value: { status: "added", todos: [{ id: 1, title: "Write tests", done: true }] } }
      : entry),
  }],
});
