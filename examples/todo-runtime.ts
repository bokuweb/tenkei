import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { createReadStream, readFileSync, readdirSync, statSync } from "node:fs";
import { resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";

import {
  captureRuntimeDescendantCounts, captureRuntimeEvidence, checkpointRuntimeDescendantCounts,
  createRuntimeMutationSwitch, withAutomaticDescendantCounts, withRuntimeCallBudget, withRuntimeDescendant,
} from "../ts/observation-capture.ts";
import { withPreloadedEsmDescendant } from "../ts/esm-descendant-plan.ts";
import type { Json, Mismatch, Step } from "../ts/index.ts";
import { RUNTIME_VIOLATION_EXIT_CODE } from "../ts/mutation.ts";
import type { ObservationRoute } from "../ts/observation.ts";

const directory = resolve(isMainThread ? process.argv[2] ?? "target/tenkei-wasm" : workerData.directory);
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

function todoTrace(): string | URL {
  const path = process.env.TENKEI_TODO_RUNTIME_TRACE;
  if (path === undefined) return new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
  if (!statSync(path).isDirectory()) return path;
  const histories = readdirSync(path, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".itf.json"));
  if (histories.length !== 1) throw new Error(`Expected one Todo ITF file in ${path}, found ${histories.length}`);
  return `${path}${sep}${histories[0].name}`;
}

let trace = "";
for await (const chunk of createReadStream(todoTrace(), { encoding: "utf8" })) trace += chunk;
const steps: Step[] = JSON.parse(wasm.parseTrace(trace));
const completionSites = process.argv[4] === "--completion-sites";
const logicalSite = process.argv[4] === "--logical-site";
const key: ObservationRoute = {
  law: completionSites ? "todo.completion" : "todo.unique_ids",
  test: "todo-runtime",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
};
const site = "todo.duplicate.skip";
const advanceSite = "todo.replay.advance";
const childMode = process.argv[3];
const instrumented = childMode === "--descendant-esm" || workerData?.mode === "--esm-worker";
const replayChild = new URL("./todo-replay-child.ts", import.meta.url);
const todoTargets = [{
  path: fileURLToPath(new URL("./todo.ts", import.meta.url)),
  sites: completionSites ? [
    { id: "todo.add.done", line: 52, column: 72 },
    { id: "todo.toggle.done", line: 58, column: 21 },
  ] : logicalSite ? [{ id: "todo.duplicate.fallback", line: 48, column: 36 }]
    : [{ id: site, line: 47, column: 59 }],
}];

async function replayInstrumented(runtime: ReturnType<typeof createRuntimeMutationSwitch>): Promise<Json[]> {
  const { withInstrumentedEsm } = await import("../ts/esm-instrumentation.ts");
  return withInstrumentedEsm(runtime, todoTargets, async () => {
    const { TodoApp } = await import("./todo.ts");
    const app = new TodoApp();
    return steps.map(({ command }) => app.dispatch(command));
  });
}

let TodoApp: typeof import("./todo.ts").TodoApp;

function replay(
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
  history = steps,
  app = new TodoApp(),
): Json[] {
  runtime.declare(site);
  return history.map(({ command }) =>
    app.dispatch(command, (present) => runtime.choose(site, present, false)));
}

function replayWithCursor(runtime: ReturnType<typeof createRuntimeMutationSwitch>): Json[] {
  const app = new TodoApp();
  const observations: Json[] = [];
  for (let index = 0; index < steps.length;) {
    const observation = app.dispatch(steps[index].command);
    if (runtime.choose(advanceSite, true, false)) {
      observations.push(observation);
      index++;
    }
  }
  return observations;
}

function replayInChild(env: NodeJS.ProcessEnv, mode = "--descendant"): Json[] {
  const output = execFileSync(process.execPath, [fileURLToPath(import.meta.url), directory, mode], {
    env, encoding: "utf8",
  });
  return JSON.parse(output);
}

function replayLoopInDescendant(runtime: ReturnType<typeof createRuntimeMutationSwitch>, mode: string): Json[] {
  const result = withRuntimeDescendant(runtime, key, (env) => replayInChild(env, mode));
  if (result.telemetry !== "captured") throw new Error(`Expected Todo descendant telemetry, received ${result.telemetry}`);
  return result.value;
}

function replayInWorker(
  env: NodeJS.ProcessEnv,
  signal: AbortSignal,
  mode: "--worker" | "--worker-stream" | "--esm-worker" | "--preload-worker",
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
  execArgv: readonly string[] = [],
): Promise<Json[]> {
  const worker = mode === "--preload-worker"
    ? new Worker(replayChild, { workerData: steps.map(({ command }) => command), env, execArgv: [...execArgv] })
    : new Worker(new URL(import.meta.url), { workerData: { directory, mode }, env, execArgv: [] });
  return new Promise((fulfilled, rejected) => {
    let observations: Json[] | undefined;
    let checkpoint: ReturnType<typeof setInterval> | undefined;
    const stop = () => { void worker.terminate(); };
    signal.addEventListener("abort", stop, { once: true });
    worker.on("message", (message: Json[] | "checkpoint") => {
      if (message !== "checkpoint") {
        observations = message;
        return;
      }
      checkpoint = setInterval(() => {
        if ((runtime.count(site)?.evaluations ?? 0) > 0) {
          clearInterval(checkpoint);
          worker.postMessage("continue");
        }
      }, 10);
    });
    worker.once("error", rejected);
    worker.once("exit", (code) => {
      clearInterval(checkpoint);
      signal.removeEventListener("abort", stop);
      if (code === 0 && observations !== undefined) fulfilled(observations);
      else rejected(Object.assign(new Error(`Todo worker exited with status ${code} without a successful replay`), {
        status: code,
      }));
    });
  });
}

async function replayWithCheckpoint(runtime: ReturnType<typeof createRuntimeMutationSwitch>): Promise<Json[]> {
  if (!parentPort) throw new Error("Todo streaming replay requires a worker");
  const app = new TodoApp();
  const actual = replay(runtime, steps.slice(0, 3), app);
  if (!checkpointRuntimeDescendantCounts(runtime)) throw new Error("Could not publish the Todo checkpoint");
  const resume = once(parentPort, "message");
  parentPort.postMessage("checkpoint");
  await resume;
  return [...actual, ...replay(runtime, steps.slice(3), app)];
}

const runtime = createRuntimeMutationSwitch(wasm);
try {
  if (!instrumented) ({ TodoApp } = await import("./todo.ts"));
  if (instrumented) {
    const actual = await withAutomaticDescendantCounts(runtime, () => replayInstrumented(runtime));
    if (parentPort) parentPort.postMessage(actual);
    else process.stdout.write(JSON.stringify(actual));
  } else if (childMode === "--descendant-loop" || childMode === "--descendant-chain") {
    const actual = withAutomaticDescendantCounts(runtime, () => {
      if (childMode === "--descendant-loop") return replayWithCursor(runtime);
      runtime.choose("todo.replay.relay", true, true);
      return replayLoopInDescendant(runtime, "--descendant-loop");
    });
    process.stdout.write(JSON.stringify(actual));
  } else if (!isMainThread || childMode === "--descendant") {
    const actual = workerData?.mode === "--worker-stream" ? await replayWithCheckpoint(runtime) : replay(runtime);
    captureRuntimeDescendantCounts(runtime);
    if (parentPort) parentPort.postMessage(actual);
    else process.stdout.write(JSON.stringify(actual));
  } else {
    const mode = childMode;
    let actual: Json[];
    if (mode === "--child-loop" || mode === "--child-chain") {
      actual = withRuntimeCallBudget(runtime, key, () => {
        if (mode === "--child-loop") return replayLoopInDescendant(runtime, "--descendant-loop");
        runtime.choose("todo.replay.relay", true, true);
        return replayLoopInDescendant(runtime, "--descendant-chain");
      });
    } else if (mode === "--preload-child" || mode === "--preload-worker") {
      const result = await withPreloadedEsmDescendant(runtime, key, { wasmDirectory: directory, targets: todoTargets },
        (env, signal, execArgv) => {
          if (mode === "--preload-worker") return replayInWorker(env, signal, mode, runtime, execArgv);
          const commands = JSON.stringify(steps.map(({ command }) => command));
          const output = execFileSync(process.execPath, [fileURLToPath(replayChild), commands], {
            env, encoding: "utf8",
          });
          return JSON.parse(output) as Json[];
        });
      if (result.telemetry !== "captured") throw new Error(`Expected Todo preload telemetry, received ${result.telemetry}`);
      actual = result.value;
    } else if (mode === "--worker" || mode === "--worker-stream" || mode === "--esm-worker"
        || mode === "--child-process" || mode === "--esm-child") {
      const result = mode === "--child-process" || mode === "--esm-child"
        ? withRuntimeDescendant(runtime, key, (env) =>
          replayInChild(env, mode === "--esm-child" ? "--descendant-esm" : "--descendant"))
        : await withRuntimeDescendant(runtime, key, (env, signal) => replayInWorker(env, signal, mode, runtime));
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
