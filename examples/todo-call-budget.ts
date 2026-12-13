import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import type { Json, Step } from "../ts/index.ts";
import {
  RuntimeCallCut, calibrateRuntimeCallBudgets, createMutationSwitch, createTestCallMeter, validateRuntimeCallCut,
} from "../ts/mutation.ts";
import type { RuntimeCallBudget, RuntimeEvidence } from "../ts/mutation.ts";
import {
  captureRuntimeEvidence, createRuntimeMutationSwitch, withRuntimeCallBudget,
} from "../ts/observation-capture.ts";
import { encodeObservationEvidence } from "../ts/observation.ts";
import type { ObservationRoute } from "../ts/observation.ts";
import { TodoApp } from "./todo.ts";

const directory = resolve(process.argv[2] ?? "target/tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

const managed = process.argv[3] === "--runtime-gap";
const mode = managed ? process.argv[4] : undefined;
if (mode !== undefined && mode !== "before-cut" && mode !== "after-cut" &&
    mode !== "clean-clock" && mode !== "native-setup") {
  throw new Error("Expected before-cut, after-cut, clean-clock, or native-setup");
}

const trace = new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
const source = mode === "native-setup"
  ? execFileSync(process.execPath, [
    "-e", 'process.stdout.write(require("node:fs").readFileSync(process.argv[1], "utf8"))',
    fileURLToPath(trace),
  ], { encoding: "utf8" })
  : readFileSync(trace, "utf8");
const steps: Step[] = JSON.parse(wasm.parseTrace(source));
const key: ObservationRoute = {
  law: "todo.replay_progress",
  test: "todo-call-budget",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
};
const site = "todo.replay.advance";

type ClockRead = "before-cut" | "after-cut" | "clean-clock";

function observeReplay(
  runtime: ReturnType<typeof createMutationSwitch>,
  clockRead?: ClockRead,
): Json[] {
  const app = new TodoApp();
  const actual: Json[] = [];
  let stalled = false;
  try {
    for (let index = 0; index < steps.length;) {
      const observation = app.dispatch(steps[index].command);
      if (runtime.choose(site, true, false)) {
        actual.push(observation);
        index++;
      } else if (!stalled) {
        stalled = true;
        if (clockRead === "before-cut") Date.now();
      }
    }
  } finally {
    if (stalled && clockRead === "after-cut") Date.now();
  }
  if (clockRead === "clean-clock") Date.now();
  checkObservations(actual);
  return actual;
}

function checkObservations(actual: Json[]): void {
  const expected = steps.map((step) => step.expected);
  const mismatch = JSON.parse(wasm.compareObservations(JSON.stringify({ law: key.law, expected, actual })));
  if (mismatch) throw new Error(JSON.stringify(mismatch));
}

function replay(active?: string, budget?: RuntimeCallBudget): RuntimeEvidence {
  const runtime = createMutationSwitch(wasm, active);
  try {
    runtime.enableCallBudget(key, budget);
    return JSON.parse(runtime.evidence(encodeObservationEvidence(wasm, key, observeReplay(runtime))));
  } finally {
    runtime.free();
  }
}

function replayWithSharedBudget(): void {
  const grant = { law: key.law, test: key.test, active_site: site, limit: steps.length * 2 };
  const meter = createTestCallMeter(wasm, grant);
  const first = createMutationSwitch(wasm, site);
  const second = createMutationSwitch(wasm, site);
  const nextKey: ObservationRoute = {
    ...key,
    route: { kind: "fixed_history", id: "todo-lifecycle-retry" },
  };
  const dispatchSite = "todo.replay.dispatch";
  try {
    first.enableTestCallBudget(key, meter);
    const canAdvance = first.choose(site, true, false);
    const app = new TodoApp();
    const actual = steps.map(({ command }) => {
      first.choose(dispatchSite, true, true);
      return app.dispatch(command);
    });
    checkObservations(actual);
    const completed = JSON.parse(first.evidence(encodeObservationEvidence(wasm, key, actual)));

    second.enableTestCallBudget(nextKey, meter);
    const retry = new TodoApp();
    try {
      for (let index = 0; index < steps.length;) {
        second.choose(dispatchSite, true, true);
        retry.dispatch(steps[index].command);
        if (canAdvance) index++;
      }
    } catch (error) {
      if (!(error instanceof RuntimeCallCut) || !validateRuntimeCallCut(wasm, error.receipt, grant)) throw error;
      console.log(JSON.stringify({ completed, cut: error.receipt }));
      return;
    }
    throw new Error("Retry should have reached the shared comparison limit");
  } finally {
    first.free();
    second.free();
    meter.free();
  }
}

if (process.argv[3] === "--test-scope") {
  replayWithSharedBudget();
} else if (managed) {
  const clockRead = mode === "native-setup" ? undefined : mode;
  const runtime = createRuntimeMutationSwitch(wasm);
  try {
    const actual = withRuntimeCallBudget(runtime, key, () => observeReplay(runtime, clockRead));
    captureRuntimeEvidence(wasm, runtime, key, actual);
  } finally {
    runtime.free();
  }
} else {
  const budgets = calibrateRuntimeCallBudgets(wasm, site, [replay()], [replay()]);
  const [budget] = budgets;
  if (!budget) throw new Error("Todo history did not establish a stable comparison budget");
  let cutoff: RuntimeCallCut | undefined;
  try {
    replay(site, budget);
  } catch (error) {
    if (!(error instanceof RuntimeCallCut)) throw error;
    cutoff = error;
  }
  if (!cutoff || !validateRuntimeCallCut(wasm, cutoff.receipt, budgets)) {
    throw new Error("Todo replay did not produce a valid live cutoff");
  }
  console.log(JSON.stringify(cutoff.receipt));
}
