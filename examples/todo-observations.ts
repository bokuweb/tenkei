import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

import { TodoApp } from "./todo.ts";
import { captureObservations } from "../ts/observation-capture.ts";
import type { Step } from "../ts/index.ts";

const directory = resolve(process.argv[2] ?? "target/tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
const trace = new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
const steps: Step[] = JSON.parse(wasm.parseTrace(readFileSync(trace, "utf8")));
const app = new TodoApp();

captureObservations(wasm, {
  law: "todo.unique_ids",
  test: "todo-observations",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
}, steps.map(({ command }) => app.dispatch(command)));
