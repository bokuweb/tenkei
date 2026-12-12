import { install } from "@sinonjs/fake-timers";
import type { GlobalTimers, InstalledClock, TimerId } from "@sinonjs/fake-timers";

export type OracleClockOptions = {
  /** Starting Unix time, in milliseconds. */
  now?: number;
  /** Maximum number of timer callbacks run while the body is pending. */
  maxTimers?: number;
  /** Optional limit on consecutive host turns spent waiting without virtual timers. */
  maxIdleTurns?: number;
};

export class OracleClockLimitError extends Error {
  override name = "OracleClockLimitError";
  readonly law = "bounded clock";
  readonly checkpoint = "clock";
  readonly maxTimers: number;

  constructor(maxTimers: number) {
    super(`bounded clock: the controlled clock reached its limit of ${maxTimers} timer callbacks`);
    this.maxTimers = maxTimers;
  }
}

export class OracleClockIdleError extends Error {
  override name = "OracleClockIdleError";
  readonly maxIdleTurns: number;

  constructor(maxIdleTurns: number) {
    super(`oracle clock scope remained pending without timers for ${maxIdleTurns} host turns`);
    this.maxIdleTurns = maxIdleTurns;
  }
}

type Completion<T> =
  | { kind: "pending" }
  | { kind: "returned"; value: T }
  | { kind: "threw"; error: unknown };

const ambientMethods = ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] as const;
type SchedulingClock = Pick<GlobalTimers<TimerId>, "setTimeout" | "setInterval">;

let inUse = false;

function nextHostTurn(): Promise<void> {
  if (typeof globalThis.setImmediate === "function") {
    return new Promise((resolve) => { globalThis.setImmediate(resolve); });
  }
  return new Promise((resolve, reject) => {
    const { port1, port2 } = new MessageChannel();
    const close = () => {
      port1.close();
      port2.close();
    };
    try {
      port1.onmessage = () => {
        close();
        resolve();
      };
      port1.onmessageerror = () => {
        close();
        reject(new Error("The oracle clock could not wait for a host turn"));
      };
      port2.postMessage(null);
    } catch (error) {
      close();
      reject(error);
    }
  });
}

/** Check whether a promise fulfills or rejects within the specified host turns. */
export function withinTurns(promise: PromiseLike<unknown>, turns: number): Promise<boolean> {
  if (!Number.isSafeInteger(turns) || turns < 0) {
    throw new RangeError("Oracle clock turns must be a nonnegative safe integer");
  }
  let settled = false;
  const noteSettlement = () => { settled = true; return true; };
  const observed = Promise.resolve(promise).then(noteSettlement, noteSettlement);
  const deadline = async () => {
    for (let turn = 0; turn < turns && !settled; turn++) await nextHostTurn();
    // Include a resolution already queued at the time of the deadline.
    await undefined;
    return settled;
  };
  return Promise.race([observed, deadline()]);
}

function observeTimers(clock: SchedulingClock, scheduled: () => void, failed: (error: unknown) => void): void {
  for (const method of ["setTimeout", "setInterval"] as const) {
    const schedule = clock[method].bind(clock);
    clock[method] = (callback: (...args: unknown[]) => unknown, delay: number, ...args: unknown[]) => {
      // The timer engine also accepts string callbacks on hosts that support them.
      const wrapped = typeof callback === "function" ? function (this: unknown, ...params: unknown[]) {
        try {
          const work = callback.apply(this, params);
          void Promise.resolve(work).catch(failed);
        } catch (error) {
          failed(error);
        }
      } : callback;
      const timer = schedule(wrapped, delay, ...args);
      scheduled();
      return timer;
    };
  }
}

/** Drive ambient timers and Date within one exclusive, asynchronous test scope. */
export async function withOracleClock<T>(
  body: () => T | PromiseLike<T>,
  { now = 0, maxTimers = 1000, maxIdleTurns }: OracleClockOptions = {},
): Promise<T> {
  if (!Number.isSafeInteger(now) || Math.abs(now) > 8_640_000_000_000_000) {
    throw new RangeError("Oracle clock now must be a valid Unix time in milliseconds");
  }
  if (!Number.isSafeInteger(maxTimers) || maxTimers < 0) {
    throw new RangeError("Oracle clock maxTimers must be a nonnegative safe integer");
  }
  if (maxIdleTurns !== undefined && (!Number.isSafeInteger(maxIdleTurns) || maxIdleTurns < 0)) {
    throw new RangeError("Oracle clock maxIdleTurns must be a nonnegative safe integer");
  }
  if (inUse) throw new Error("An ambient oracle clock scope is already active");

  const descriptors = ambientMethods.map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const);
  inUse = true;
  let clock: InstalledClock | undefined;
  try {
    clock = install({ now, toFake: [...ambientMethods] });
    const state: { completion: Completion<T> } = { completion: { kind: "pending" } };
    let resume: (() => void) | undefined;
    const wake = () => {
      resume?.();
      resume = undefined;
    };
    const settle = (completion: Completion<T>) => {
      if (state.completion.kind === "pending") {
        state.completion = completion;
        wake();
      }
    };
    const fail = (error: unknown) => settle({ kind: "threw", error });
    observeTimers(clock, wake, fail);
    const runBody = async (): Promise<T> => body();
    void runBody().then((value) => settle({ kind: "returned", value }), fail);

    let fired = 0;
    let idleTurns = 0;
    await nextHostTurn();
    while (state.completion.kind === "pending") {
      if (clock.countTimers() > 0) {
        if (fired === maxTimers) throw new OracleClockLimitError(maxTimers);
        clock.next();
        fired++;
        idleTurns = 0;
      } else if (maxIdleTurns === undefined) {
        // Real I/O can schedule more work without making an idle clock spin.
        await new Promise<void>((resolve) => { resume = resolve; });
      } else {
        if (idleTurns === maxIdleTurns) throw new OracleClockIdleError(maxIdleTurns);
        idleTurns++;
      }
      await nextHostTurn();
    }
    if (state.completion.kind === "threw") throw state.completion.error;
    return state.completion.value;
  } finally {
    try {
      try {
        clock?.uninstall();
      } finally {
        for (const [name, descriptor] of descriptors) {
          if (descriptor) Object.defineProperty(globalThis, name, descriptor);
          else Reflect.deleteProperty(globalThis, name);
        }
      }
    } finally {
      inUse = false;
    }
  }
}
