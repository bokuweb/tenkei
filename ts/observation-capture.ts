import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

import type { Json } from "./index.ts";
import { createMutationSwitch, RUNTIME_CALL_CUT_EXIT_CODE, RuntimeCallCut } from "./mutation.ts";
import type { MutationBindings, RuntimeCallBudget, RuntimeWorkPolicy } from "./mutation.ts";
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
