import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { isMainThread } from "node:worker_threads";

import type { Json } from "./index.ts";
import { createMutationSwitch, RUNTIME_CALL_CUT_EXIT_CODE, RuntimeCallCut } from "./mutation.ts";
import type { MutationBindings, RuntimeCallBudget, RuntimeWorkPolicy } from "./mutation.ts";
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

export function createRuntimeMutationSwitch(bindings: MutationBindings) {
  return createMutationSwitch(bindings, process.env.TENKEI_ORACLE_ACTIVE_MUTATION);
}

/** Run one synchronous route with the budget supplied by the native runner. */
export function withRuntimeCallBudget<T>(
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
  key: ObservationRoute,
  run: () => T,
): T {
  const plan = process.env.TENKEI_ORACLE_CALL_BUDGET_FILE;
  const budgets: RuntimeCallBudget[] = plan === undefined ? [] : JSON.parse(readFileSync(plan, "utf8"));
  const matching = budgets.filter((budget) => isDeepStrictEqual(budget.key, key));
  if (matching.length > 1) throw new Error("Duplicate call budget for the same observation route");
  runtime.enableCallBudget(key, matching[0]);
  try {
    return run();
  } catch (error) {
    const path = process.env.TENKEI_ORACLE_CALL_CUT_FILE;
    if (!(error instanceof RuntimeCallCut) || path === undefined) throw error;
    const receipt = { pid: process.pid, cut: error.receipt };
    writeFileSync(path, JSON.stringify(receipt) + "\n", { flag: "wx", encoding: "utf8" });
    process.exit(RUNTIME_CALL_CUT_EXIT_CODE);
  }
}

/** Append observation and runtime mutation telemetry for a single complete test route. */
export function captureRuntimeEvidence(
  bindings: ObservationBindings,
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
  key: ObservationRoute,
  observations: readonly Json[],
  work?: RuntimeWorkPolicy,
): void {
  const destination = process.env.TENKEI_ORACLE_RUNTIME_FILE;
  if (destination === undefined) return;
  const observation = encodeObservationEvidence(bindings, key, observations);
  appendFileSync(destination, runtime.evidence(observation, work) + "\n", "utf8");
}

type RuntimeProgressPlan = {
  active_site: string;
  horizon_ms: number;
  routes: ObservationRoute[];
};

/** Capture a complete Node route that owns the asynchronous work it awaits. */
export async function captureRuntimeProgress<T extends readonly Json[]>(
  bindings: ObservationBindings,
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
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
  const observed = granted
    ? await trackNodeProgress(observe, {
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
    : await observe();
  captureRuntimeEvidence(bindings, runtime, key, observed);
  return observed;
}
