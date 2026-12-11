import { appendFileSync } from "node:fs";

import type { Json } from "./index.ts";
import { createMutationSwitch } from "./mutation.ts";
import type { MutationBindings, RuntimeWorkPolicy } from "./mutation.ts";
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
