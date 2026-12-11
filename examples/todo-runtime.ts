import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

import { TodoApp } from "./todo.ts";
import { captureRuntimeEvidence, createRuntimeMutationSwitch } from "../ts/observation-capture.ts";
import type { Mismatch, Step } from "../ts/index.ts";
import { RUNTIME_VIOLATION_EXIT_CODE } from "../ts/mutation.ts";
import type { ObservationRoute } from "../ts/observation.ts";

const directory = resolve(process.argv[2] ?? "target/tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

const trace = new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
const steps: Step[] = JSON.parse(wasm.parseTrace(readFileSync(trace, "utf8")));
const key: ObservationRoute = {
  law: "todo.unique_ids",
  test: "todo-runtime",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
};
const site = "todo.duplicate.skip";
const runtime = createRuntimeMutationSwitch(wasm);
try {
  runtime.declare(site);
  const app = new TodoApp();
  const actual = steps.map(({ command }) =>
    app.dispatch(command, (present) => runtime.choose(site, present, false)));
  captureRuntimeEvidence(wasm, runtime, key, actual);

  const expected = steps.map(({ expected }) => expected);
  const mismatch: Mismatch | null = JSON.parse(wasm.compareObservations(
    JSON.stringify({ law: key.law, expected, actual }),
  ));
  if (mismatch) {
    console.error("TENKEI_ORACLE_ROUTED_VIOLATION " + JSON.stringify({
      test: key.test,
      route: key.route,
      kind: "behavior",
      witness: { law: mismatch.law, checkpoint: String(mismatch.step), path: mismatch.path },
    }));
    process.exitCode = RUNTIME_VIOLATION_EXIT_CODE;
  }
} finally {
  runtime.free();
}
