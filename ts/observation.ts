import type { Json } from "./index.ts";
import { encodeObservation } from "./json.ts";

export type ObservationRoute = {
  law: string;
  test: string;
  route:
    | { kind: "constructed"; name: string }
    | { kind: "fixed_history"; id: string }
    | { kind: "fixed_seed"; seed: number }
    | { kind: "enumerated_case"; index: number };
};

export type ObservationBindings = {
  encodeObservationEvidence(source: string): string;
};

/** Serialize one complete ordered trace as a digest record for authored-gap. */
export function encodeObservationEvidence(
  bindings: ObservationBindings,
  key: ObservationRoute,
  observations: readonly Json[],
): string {
  return bindings.encodeObservationEvidence(JSON.stringify({ key, observations }, (name, value) => {
    if (Object.is(value, -0)) {
      throw new Error("JSON cannot preserve negative zero; encode the observation before capturing it");
    }
    return encodeObservation(name, value);
  }));
}
