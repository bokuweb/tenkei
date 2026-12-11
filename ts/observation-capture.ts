import { appendFileSync } from "node:fs";

import type { Json } from "./index.ts";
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
