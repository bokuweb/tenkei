import { vi } from "vitest";
import { OracleClockLimitError } from "../ts/clock.ts";
import { recordClockLimit } from "./laws.ts";

/** Share the Vitest timer queue with drivers that advance it directly. */
export function useOracleClock({ maxTimers = 1000, now = 0 } = {}) {
  if (!Number.isSafeInteger(maxTimers) || maxTimers < 0) throw new RangeError("Invalid timer budget");
  if (!Number.isSafeInteger(now)) throw new RangeError("Invalid clock start");
  if (vi.isFakeTimers()) throw new Error("The oracle clock requires real timers at entry");
  const { setTimeout, setInterval } = globalThis;
  vi.useFakeTimers({
    now, loopLimit: maxTimers + 2,
    toFake: ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "Date"],
  });
  let remaining = maxTimers;
  let released = false;
  let failure: OracleClockLimitError | undefined;
  function bounded(schedule: typeof setTimeout | typeof setInterval) {
    return new Proxy(schedule, {
      apply(target, receiver, [callback, delay, ...args]) {
        if (typeof callback !== "function") return Reflect.apply(target, receiver, [callback, delay, ...args]);
        const handle = Reflect.apply(target, receiver, [function(this: unknown, ...values: unknown[]) {
          if (remaining-- > 0) return Reflect.apply(callback, this, values);
          clearInterval(handle);
          if (!recordClockLimit(maxTimers)) failure ??= new OracleClockLimitError(maxTimers);
        }, delay, ...args]);
        return handle;
      },
    });
  }
  globalThis.setTimeout = bounded(globalThis.setTimeout) as typeof setTimeout;
  globalThis.setInterval = bounded(globalThis.setInterval) as typeof setInterval;
  return {
    async advanceBy(milliseconds: number) {
      if (!Number.isSafeInteger(milliseconds) || milliseconds < 0) throw new RangeError("Invalid clock duration");
      await vi.advanceTimersByTimeAsync(milliseconds);
      if (failure) throw failure;
    },
    async runAll() {
      try {
        await vi.runAllTimersAsync();
      } catch (cause) {
        // Large queues can also trip Vitest's loop guard after our budget is spent.
        throw failure ?? cause;
      }
      if (failure) throw failure;
    },
    release() {
      if (released) return;
      released = true;
      vi.useRealTimers();
      Object.assign(globalThis, { setTimeout, setInterval });
      if (failure) throw failure;
    },
  };
}
