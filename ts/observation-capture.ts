import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { isMainThread } from "node:worker_threads";

import type { Json } from "./index.ts";
import { createMutationSwitch, createTestCallMeter, RUNTIME_CALL_CUT_EXIT_CODE, RuntimeCallCut } from "./mutation.ts";
import type {
  MutationBindings, RuntimeCallBudget, RuntimeTestCallBudget, RuntimeTestCallMeter, RuntimeWorkPolicy,
} from "./mutation.ts";
import { withNodeClockTracking } from "./node-clock.ts";
import type { NodeClockState } from "./node-clock.ts";
import { trackNodeProgress } from "./node-progress.ts";
import { encodeObservationEvidence } from "./observation.ts";
import type { ObservationBindings, ObservationRoute } from "./observation.ts";

/** Append one digest into the isolated authored-gap capture when it is enabled. */
export function captureObservations(
  bindings: ObservationBindings,
  key: ObservationRoute,
  observations: readonly Json[],
): void {
  const destination = process.env.TENKEI_ORACLE_OBSERVATIONS_FILE;
  if (destination === undefined) return;
  const record = encodeObservationEvidence(bindings, key, observations);
  appendFileSync(destination, record + "\n", "utf8");
}

const runtimeClock = Symbol("runtime clock");
type RuntimeClock = NodeClockState & { clockedAtCut?: boolean };
type RunningTestCalls = RuntimeClock & {
  plan: RuntimeTestCallBudget;
  meter: RuntimeTestCallMeter;
};
type RuntimeClockState = RuntimeClock & {
  bindings: MutationBindings;
  testCalls?: RunningTestCalls;
};
type RuntimeMutationSwitch = ReturnType<typeof createMutationSwitch> & { [runtimeClock]: RuntimeClockState };

const testCallsByBinding = new WeakMap<MutationBindings["TestCallMeter"], Map<string, RunningTestCalls>>();

export function createRuntimeMutationSwitch(bindings: MutationBindings): RuntimeMutationSwitch {
  let clocked = false;
  const state: RuntimeClockState = {
    bindings,
    get clocked() { return clocked; },
    set clocked(value) {
      clocked = value;
      if (value && state.testCalls) state.testCalls.clocked = true;
    },
  };
  const runtime = createMutationSwitch(bindings, process.env.TENKEI_ORACLE_ACTIVE_MUTATION, () => {
    const clock = state.testCalls ?? state;
    clock.clockedAtCut ??= clock.clocked;
  });
  return { ...runtime, [runtimeClock]: state };
}

/**
 * Track real clocks and I/O until the route returns or its native Promise settles.
 * Use an async callback to await a custom thenable in the route.
 */
export function withRuntimeClockTracking<T>(runtime: RuntimeMutationSwitch, run: () => T): T {
  return withNodeClockTracking(runtime[runtimeClock], run);
}

function attachTestCallBudget(
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  planFile: string,
  plan: RuntimeTestCallBudget,
): void {
  const state = runtime[runtimeClock];
  const { bindings } = state;
  let plans = testCallsByBinding.get(bindings.TestCallMeter);
  if (plans === undefined) {
    plans = new Map();
    testCallsByBinding.set(bindings.TestCallMeter, plans);
  }
  let current = plans.get(planFile);
  if (current !== undefined) {
    if (!isDeepStrictEqual(current.plan, plan)) throw new Error("Test call budget changed during execution");
  } else {
    const meter = createTestCallMeter(bindings, plan);
    current = { plan, meter, clocked: false };
    plans.set(planFile, current);
  }
  if (key.law !== plan.law || key.test !== plan.test) {
    runtime.enableCallBudget(key);
    return;
  }
  runtime.enableTestCallBudget(key, current.meter);
  state.testCalls = current;
  current.clocked ||= state.clocked;
}

/** Run one synchronous route with the budget supplied by the native runner. */
export function withRuntimeCallBudget<T>(
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  run: () => T,
): T {
  const planFile = process.env.TENKEI_ORACLE_CALL_BUDGET_FILE;
  if (planFile === undefined) {
    runtime.enableCallBudget(key);
  } else {
    const plan: RuntimeCallBudget[] | RuntimeTestCallBudget = JSON.parse(readFileSync(planFile, "utf8"));
    if (Array.isArray(plan)) {
      const matching = plan.filter((budget) => isDeepStrictEqual(budget.key, key));
      if (matching.length > 1) throw new Error("Duplicate call budget for the same observation route");
      runtime.enableCallBudget(key, matching[0]);
    } else {
      attachTestCallBudget(runtime, key, planFile, plan);
    }
  }
  try {
    return withRuntimeClockTracking(runtime, run);
  } catch (error) {
    const path = process.env.TENKEI_ORACLE_CALL_CUT_FILE;
    if (!(error instanceof RuntimeCallCut) || path === undefined) throw error;
    const state = runtime[runtimeClock];
    const receipt = {
      pid: process.pid,
      cut: error.receipt,
      ...((state.testCalls ?? state).clockedAtCut ? { clocked: true } : {}),
    };
    writeFileSync(path, JSON.stringify(receipt) + "\n", { flag: "wx", encoding: "utf8" });
    process.exit(RUNTIME_CALL_CUT_EXIT_CODE);
  }
}

/** Append observation and runtime mutation telemetry for a single complete test route. */
export function captureRuntimeEvidence(
  bindings: ObservationBindings,
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  observations: readonly Json[],
  work?: RuntimeWorkPolicy,
): void {
  const destination = process.env.TENKEI_ORACLE_RUNTIME_FILE;
  if (destination === undefined) return;
  const observation = encodeObservationEvidence(bindings, key, observations);
  const evidence = runtime.evidence(observation, work, runtime[runtimeClock].clocked);
  appendFileSync(destination, evidence + "\n", "utf8");
}

type RuntimeProgressPlan = {
  active_site: string;
  horizon_ms: number;
  routes: ObservationRoute[];
};

/** Capture a complete Node route that owns the asynchronous work it awaits. */
export async function captureRuntimeProgress<T extends readonly Json[]>(
  bindings: ObservationBindings,
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  observe: () => T | PromiseLike<T>,
): Promise<T> {
  if (isMainThread) runtime.enableProgressTracking(key);
  const planFile = isMainThread ? process.env.TENKEI_ORACLE_PROGRESS_PLAN_FILE : undefined;
  const receiptFile = process.env.TENKEI_ORACLE_PROGRESS_CUT_FILE;
  const active = process.env.TENKEI_ORACLE_ACTIVE_MUTATION;
  const plan: RuntimeProgressPlan | undefined =
    planFile === undefined ? undefined : JSON.parse(readFileSync(planFile, "utf8"));
  const granted = plan !== undefined && receiptFile !== undefined && active !== undefined &&
    plan.active_site === active && Number.isSafeInteger(plan.horizon_ms) && plan.horizon_ms >= 500 &&
    plan.routes.filter((route) => isDeepStrictEqual(key, route)).length === 1;
  const tracked = () => withRuntimeClockTracking(runtime, async () => observe());
  const observed = granted
    ? await trackNodeProgress(tracked, {
      idleMs: 500,
      horizonMs: plan.horizon_ms,
      onIdle(elapsedMs) {
        const infections = runtime.count(active)?.infections;
        if (infections === undefined || !Number.isSafeInteger(infections) || infections <= 0) return;
        const receipt = {
          pid: process.pid,
          cut: {
            key, active_site: active, idle_ms: Math.floor(elapsedMs), selected_infections: infections,
          },
        };
        writeFileSync(receiptFile, JSON.stringify(receipt) + "\n", { flag: "wx", encoding: "utf8" });
        process.exit(88);
      },
    })
    : await tracked();
  captureRuntimeEvidence(bindings, runtime, key, observed);
  return observed;
}
