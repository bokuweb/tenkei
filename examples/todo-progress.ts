import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

import type { Json, Step } from "../ts/index.ts";
import { captureRuntimeProgress, createRuntimeMutationSwitch } from "../ts/observation-capture.ts";
import type { ObservationRoute } from "../ts/observation.ts";
import { decodeTodoCommand, TodoApp } from "./todo.ts";

const directory = resolve(process.argv[2] ?? "target/tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

const trace = new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
const steps: Step[] = JSON.parse(wasm.parseTrace(readFileSync(trace, "utf8")));
const key: ObservationRoute = {
  law: "todo.async_delivery",
  test: "todo-progress",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
};
const runtime = createRuntimeMutationSwitch(wasm);
try {
  const actual = await captureRuntimeProgress(wasm, runtime, key, async () => {
    const app = new TodoApp();
    const observations: Json[] = [];
    for (const { command } of steps) {
      if (decodeTodoCommand(command).tag === "Toggle") {
        await (runtime.choose("todo.toggle.deliver", true, false)
          ? delay(10)
          : new Promise<void>(() => {}));
      }
      observations.push(app.dispatch(command));
    }
    return observations;
  });
  const expected = steps.map((step) => step.expected);
  const mismatch = JSON.parse(wasm.compareObservations(JSON.stringify({ law: key.law, expected, actual })));
  if (mismatch) throw new Error(JSON.stringify(mismatch));
} finally {
  runtime.free();
}
