import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";

import { TodoApp } from "./todo.ts";
import {
  captureRuntimeDescendantCounts, captureRuntimeEvidence, createRuntimeMutationSwitch, withRuntimeDescendant,
} from "../ts/observation-capture.ts";
import type { Json, Mismatch, Step } from "../ts/index.ts";
import { RUNTIME_VIOLATION_EXIT_CODE } from "../ts/mutation.ts";
import type { ObservationRoute } from "../ts/observation.ts";

const directory = resolve(isMainThread ? process.argv[2] ?? "target/tenkei-wasm" : workerData.directory);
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

function replay(runtime: ReturnType<typeof createRuntimeMutationSwitch>): Json[] {
  runtime.declare(site);
  const app = new TodoApp();
  return steps.map(({ command }) =>
    app.dispatch(command, (present) => runtime.choose(site, present, false)));
}

function replayInChild(env: NodeJS.ProcessEnv): Json[] {
  const output = execFileSync(process.execPath, [fileURLToPath(import.meta.url), directory, "--descendant"], {
    env, encoding: "utf8",
  });
  return JSON.parse(output);
}

function replayInWorker(env: NodeJS.ProcessEnv): Promise<Json[]> {
  const worker = new Worker(new URL(import.meta.url), { workerData: { directory }, env, execArgv: [] });
  return new Promise((fulfilled, rejected) => {
    let observations: Json[] | undefined;
    worker.once("message", (message: Json[]) => { observations = message; });
    worker.once("error", rejected);
    worker.once("exit", (code) => {
      if (code === 0 && observations !== undefined) fulfilled(observations);
      else rejected(new Error(`Todo worker exited with status ${code} without a successful replay`));
    });
  });
}

const runtime = createRuntimeMutationSwitch(wasm);
try {
  if (!isMainThread || process.argv[3] === "--descendant") {
    const actual = replay(runtime);
    captureRuntimeDescendantCounts(runtime);
    if (parentPort) parentPort.postMessage(actual);
    else process.stdout.write(JSON.stringify(actual));
  } else {
    const mode = process.argv[3];
    let actual: Json[];
    if (mode === "--worker" || mode === "--child-process") {
      const result = mode === "--worker"
        ? await withRuntimeDescendant(runtime, key, replayInWorker)
        : withRuntimeDescendant(runtime, key, replayInChild);
      if (result.telemetry !== "captured") throw new Error(`Expected Todo descendant telemetry, received ${result.telemetry}`);
      actual = result.value;
    } else {
      actual = replay(runtime);
    }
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
  }
} finally {
  runtime.free();
}
