import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual, types } from "node:util";
import { isMainThread } from "node:worker_threads";

import {
  DESCENDANT_CALL_CUT_EXIT_CODE, launchRuntimeDescendant, readDescendantContext, writeDescendantCounts,
} from "./descendant-capture.ts";
import type { RuntimeDescendantResult } from "./descendant-capture.ts";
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
  active: string | null;
  routeLimit?: number;
  automatic?: {
    context: NonNullable<ReturnType<typeof readDescendantContext>>;
    calls: number;
    forwardedCut?: RuntimeCallCut;
  };
  route?: { key: ObservationRoute; descendant: boolean; ambiguous?: boolean };
  testCalls?: RunningTestCalls;
};
type RuntimeMutationSwitch = ReturnType<typeof createMutationSwitch> & { [runtimeClock]: RuntimeClockState };

const automaticOwners = new Set<string>();
const checkpointCallInterval = 1024;
const testCallsByBinding = new WeakMap<MutationBindings["TestCallMeter"], Map<string, RunningTestCalls>>();

export function createRuntimeMutationSwitch(bindings: MutationBindings): RuntimeMutationSwitch {
  const active = process.env.TENKEI_ORACLE_ACTIVE_MUTATION;
  let clocked = false;
  const state: RuntimeClockState = {
    bindings,
    active: active ?? null,
    get clocked() { return clocked; },
    set clocked(value) {
      clocked = value;
      if (value && state.testCalls) state.testCalls.clocked = true;
    },
  };
  const runtime = createMutationSwitch(bindings, active, (error, comparison) => {
    const clock = state.testCalls ?? state;
    clock.clockedAtCut ??= clock.clocked;
    const scope = state.automatic;
    if (scope === undefined || scope.context.owner.limit === undefined || scope.forwardedCut !== undefined) return;
    if (!comparison) {
      if (error.clocked) scope.forwardedCut = error;
      return;
    }
    state.automatic = undefined;
    if (writeDescendantCounts(runtime.completedDescendantCounts, true, scope.context, { cut: error.receipt })) {
      process.exit(DESCENDANT_CALL_CUT_EXIT_CODE);
    }
  }, () => {
    const scope = state.automatic;
    if (scope !== undefined && ++scope.calls === checkpointCallInterval) {
      scope.calls = 0;
      writeDescendantCounts(runtime.descendantCounts, false, scope.context);
    }
  });
  return { ...runtime, [runtimeClock]: state };
}

function bindRuntimeRoute(runtime: RuntimeMutationSwitch, key: ObservationRoute, descendant = false): void {
  const state = runtime[runtimeClock];
  if (state.route === undefined) {
    state.route = { key: structuredClone(key), descendant };
    return;
  }
  const different = !isDeepStrictEqual(state.route.key, key);
  if (((descendant || state.route.descendant) && different) || (descendant && state.route.ambiguous)) {
    throw new Error("Runtime switch belongs to a different observation route");
  }
  state.route.descendant ||= descendant;
  state.route.ambiguous ||= different;
}

/** Collect telemetry from a descendant created with the supplied environment and abort signal. */
export function withRuntimeDescendant<T>(
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  launch: (env: NodeJS.ProcessEnv, signal: AbortSignal) => T,
): T extends Promise<infer Value> ? Promise<RuntimeDescendantResult<Value>> : RuntimeDescendantResult<T>;
export function withRuntimeDescendant<T>(
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  launch: (env: NodeJS.ProcessEnv, signal: AbortSignal) => T | Promise<T>,
): RuntimeDescendantResult<T> | Promise<RuntimeDescendantResult<T>> {
  bindRuntimeRoute(runtime, key, true);
  const state = runtime[runtimeClock];
  state.clocked = true;
  const limit = state.testCalls?.plan.limit ?? state.routeLimit;
  return launchRuntimeDescendant(
    key, state.active, launch, runtime.mergeDescendantSnapshot,
    limit === undefined ? undefined : {
      limit, validateSnapshot: runtime.validateDescendantSnapshot, mergeCutoff: runtime.mergeDescendantCutoff,
    },
  );
}

/** Start count capture before Node imports a descendant's entry point. */
export function beginAutomaticDescendantCounts(runtime: RuntimeMutationSwitch) {
  const context = readDescendantContext();
  if (context === undefined) return undefined;
  const { owner } = context;
  const state = runtime[runtimeClock];
  if (state.active !== owner.active) return undefined;
  if (automaticOwners.has(owner.token)) {
    throw new Error("Automatic descendant capture requires one switch for its launch");
  }
  bindRuntimeRoute(runtime, owner.key, true);
  if (owner.limit !== undefined && owner.active !== null) {
    runtime.enableCallBudget(owner.key, { key: owner.key, active_site: owner.active, limit: owner.limit });
    state.routeLimit = owner.limit;
  }
  automaticOwners.add(owner.token);
  state.automatic = { context, calls: 0 };
  const discard = () => { state.automatic = undefined; };
  const fail = (error: unknown): never => {
    const forwardedCut = state.automatic?.forwardedCut;
    discard();
    if (forwardedCut !== undefined && error === forwardedCut &&
      writeDescendantCounts(runtime.completedDescendantCounts, true, context, {
        cut: forwardedCut.receipt, forwarded: true,
      })) {
      process.exit(DESCENDANT_CALL_CUT_EXIT_CODE);
    }
    throw error;
  };
  const complete = () => {
    if (state.automatic?.forwardedCut) return fail(state.automatic.forwardedCut);
    discard();
    writeDescendantCounts(runtime.descendantCounts, true, context);
  };
  return { complete, discard, fail };
}

/** Publish this child's comparisons periodically and stop it at its authorized limit. */
export function withAutomaticDescendantCounts<T>(runtime: RuntimeMutationSwitch, run: () => T): T {
  const capture = beginAutomaticDescendantCounts(runtime);
  if (capture === undefined) return run();
  const complete = <Value>(value: Value): Value => {
    capture.complete();
    return value;
  };
  try {
    const result = run();
    return types.isPromise(result) ? result.then(complete, capture.fail) as T : complete(result);
  } catch (error) {
    return capture.fail(error);
  }
}

/** Publish this descendant's completed comparison counts to its launch owner once. */
export function captureRuntimeDescendantCounts(runtime: RuntimeMutationSwitch): boolean {
  return writeDescendantCounts(runtime.descendantCounts, true);
}

/** Publish the current comparison counts without closing the descendant's telemetry. */
export function checkpointRuntimeDescendantCounts(runtime: RuntimeMutationSwitch): boolean {
  return writeDescendantCounts(runtime.descendantCounts, false);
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

/** Run one route with the native runner's budget, up to return or native Promise settlement. */
export function withRuntimeCallBudget<T>(
  runtime: RuntimeMutationSwitch,
  key: ObservationRoute,
  run: () => T,
): T {
  bindRuntimeRoute(runtime, key);
  const planFile = process.env.TENKEI_ORACLE_CALL_BUDGET_FILE;
  const receiptFile = process.env.TENKEI_ORACLE_CALL_CUT_FILE;
  if (planFile === undefined) {
    runtime.enableCallBudget(key);
  } else {
    const plan: RuntimeCallBudget[] | RuntimeTestCallBudget = JSON.parse(readFileSync(planFile, "utf8"));
    if (Array.isArray(plan)) {
      const matching = plan.filter((budget) => isDeepStrictEqual(budget.key, key));
      if (matching.length > 1) throw new Error("Duplicate call budget for the same observation route");
      runtime.enableCallBudget(key, matching[0]);
      runtime[runtimeClock].routeLimit = matching[0]?.limit;
    } else {
      attachTestCallBudget(runtime, key, planFile, plan);
    }
  }
  const recordFailure = (error: unknown): never => {
    if (!(error instanceof RuntimeCallCut) || receiptFile === undefined) throw error;
    const state = runtime[runtimeClock];
    const receipt = {
      pid: process.pid,
      cut: error.receipt,
      ...(error.clocked || (state.testCalls ?? state).clockedAtCut ? { clocked: true } : {}),
    };
    writeFileSync(receiptFile, JSON.stringify(receipt) + "\n", { flag: "wx", encoding: "utf8" });
    process.exit(RUNTIME_CALL_CUT_EXIT_CODE);
  };
  try {
    const result = withRuntimeClockTracking(runtime, run);
    return types.isPromise(result) ? result.catch(recordFailure) as T : result;
  } catch (error) {
    return recordFailure(error);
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
  bindRuntimeRoute(runtime, key);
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
  bindRuntimeRoute(runtime, key);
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
