import { AsyncLocalStorage } from "node:async_hooks";
import { appendFileSync } from "node:fs";
import { checkWorkBound } from "../target/tenkei-wasm/tenkei.js";

type Case = { seed: number; path: string; unit?: string; route: string };
export type WorkEvidence = { id: string; count: number; ratio: number; clocked: boolean; example: Case };

const counter = new AsyncLocalStorage<WorkEvidence>();

export function countEvaluation() {
  const active = counter.getStore();
  if (active) active.count++;
}

export async function withLawWork<T>(id: string, ratio: number | undefined, run: () => Promise<T>, example: Case) {
  const log = process.env.TENKEI_ORACLE_EVENTS;
  if (ratio === undefined || !log || process.env.TENKEI_COUNT_WORK !== "1") return run();
  const { withNodeClockTracking } = await import("../ts/node-clock.ts");
  const { seed, path, unit, route } = example;
  const measurement = { id, count: 0, ratio, clocked: false, example: { seed, path, unit, route } };
  const result = await counter.run(measurement, () => withNodeClockTracking(measurement, run));
  appendFileSync(log + ".work", JSON.stringify(measurement) + "\n");
  return result;
}

function withinRatio(ratio: number, before: number, after: number) {
  const hundredths = Math.round(ratio * 100);
  if (hundredths <= 0xffffffff && hundredths / 100 === ratio) {
    return checkWorkBound(hundredths, BigInt(before), BigInt(after));
  }
  return after <= before * ratio;
}

export function workFailure(baseline: WorkEvidence[], mutant: WorkEvidence[]) {
  return baseline.flatMap(({ id, ratio, count, clocked, example }, index) => {
    const after = mutant[index];
    if (clocked || !after || after.clocked || ratio !== after.ratio || after.id !== id ||
        JSON.stringify(after.example) !== JSON.stringify(example)) return [];
    if (withinRatio(ratio, count, after.count)) return [];
    return [{
      id, seed: example.seed, path: example.path, unit: example.unit,
      checkpoint: "work", law: "work bound",
      difference: `${after.count} evaluations exceeded the limit of ${ratio} × ${count}`,
    }];
  });
}
