import { AsyncLocalStorage } from "node:async_hooks";
import { appendFileSync } from "node:fs";
import { workViolations } from "../target/tenkei-wasm/tenkei.js";

type Case = { seed: number; path: string; unit?: string; route: string; project?: string };
export type WorkEvidence = { id: string; count: number; ratio?: number; clocked: boolean; example: Case };

const counter = new AsyncLocalStorage<WorkEvidence>();

export function countEvaluation() {
  const active = counter.getStore();
  if (active) active.count++;
}

export async function withLawWork<T>(id: string, ratio: number | undefined, run: () => Promise<T>, example: Case) {
  const log = process.env.TENKEI_ORACLE_EVENTS;
  if (!log || process.env.TENKEI_COUNT_WORK !== "1") return run();
  // Vitest runs the instrumented source in a worker, outside the Node loader.
  if (!("__tenkeiGapEvaluation" in globalThis)) {
    Object.defineProperty(globalThis, "__tenkeiGapEvaluation", { value: countEvaluation, configurable: true });
  }
  const { withNodeClockTracking } = await import("../ts/node-clock.ts");
  const { seed, path, unit, route } = example;
  const measurement = { id, count: 0, ratio, clocked: false, example: { seed, path, unit, route, project: process.env.TENKEI_GAP_PROJECT } };
  const result = await counter.run(measurement, () => withNodeClockTracking(measurement, run));
  appendFileSync(log + ".work", JSON.stringify(measurement) + "\n");
  return result;
}

/** The law whose evaluations grew most, with the ratio that would reject the mutant. */
export function moreWork(baseline: WorkEvidence[], mutant: WorkEvidence[]) {
  if (baseline.length !== mutant.length || [...baseline, ...mutant].some(run => run.clocked)) return;
  const growth = baseline.flatMap(({ id, count: before }, index) => {
    const after = mutant[index].count;
    if (id !== mutant[index].id || after <= before) return [];
    return [{ law: id, before, after, bound: before ? Math.floor((100 * after - 1) / before) / 100 : 1 }];
  }).sort((a, b) => b.bound - a.bound)[0];
  return growth && { ...growth, bound: Math.max(1, growth.bound).toFixed(2) };
}

export function workFailure(baseline: WorkEvidence[], mutant: WorkEvidence[]) {
  const indices: number[] | null = JSON.parse(workViolations(JSON.stringify(baseline), JSON.stringify(mutant)));
  return (indices ?? []).map(index => {
    const { id, example, ratio, count } = baseline[index];
    return {
      id, seed: example.seed, path: example.path, unit: example.unit,
      checkpoint: "work", law: "work bound",
      difference: `${mutant[index].count} evaluations exceeded the limit of ${ratio} × ${count}`,
    };
  });
}
