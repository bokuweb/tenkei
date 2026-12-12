import type { Json, Mismatch, OracleBindings } from "./index.ts";
import { encodeObservation } from "./json.ts";

/** Convert numbered observations from an oracleProperty driver into a TanStack verdict. */
export function traceVerdict(
  bindings: Pick<OracleBindings, "compareObservations">,
  law: string,
  expected: readonly Json[],
  observations: readonly { checkpoint: string; value: unknown }[],
) {
  const actual: unknown[] = [];
  for (const { checkpoint, value } of observations) {
    if (checkpoint === "reach") continue;
    const index = String(actual.length);
    if (checkpoint !== index) {
      return { kind: "violation", checkpoint: index, difference: "checkpoint", law,
        values: { expected: index, actual: checkpoint } } as const;
    }
    if (value === undefined) {
      return { kind: "violation", checkpoint, difference: "missing observation", law,
        values: { expected: expected[actual.length], actual: value } } as const;
    }
    actual.push(value);
  }
  const diff: Mismatch | null = JSON.parse(bindings.compareObservations(
    JSON.stringify({ law, expected, actual }, encodeObservation),
  ));
  if (!diff) return { kind: "pass" } as const;
  return {
    kind: "violation",
    checkpoint: String(diff.step),
    difference: diff.path || "observation",
    law: diff.law,
    values: { expected: diff.expected, actual: diff.actual },
  } as const;
}
