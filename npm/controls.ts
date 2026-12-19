import { createQueueSchedule } from "../ts/queue.ts";
import { loadTenkei } from "./node-loader.ts";

export * from "./route.ts";
export * from "../ts/clock.ts";

const wasm = await loadTenkei();

export function forwardCut<T>(
  cuts: readonly T[],
  observed: T,
  from: number,
  same: (allowed: T, observed: T) => boolean,
): number {
  if (!Number.isSafeInteger(from) || from < 0) throw new RangeError("from must be a nonnegative safe integer");
  if (from >= cuts.length) return -1;
  return wasm.forwardCutBy(cuts as T[], observed, from, same) ?? -1;
}

export interface DataScheduler {
  schedule<T>(value: T | Promise<T>, label?: string, queue?: string): Promise<T>;
  waitOne(): Promise<void>;
  waitIdle(): Promise<void>;
  released(): readonly string[];
}

export function scheduleFrom(choices: readonly number[]): DataScheduler {
  const queue = createQueueSchedule(wasm, choices);
  return {
    schedule: (value, label, key) => queue.schedule(value, label, key).promise,
    async waitOne() { await queue.waitOne(); },
    async waitIdle() { await queue.waitIdle(Number.MAX_SAFE_INTEGER); },
    released: queue.released,
  };
}
