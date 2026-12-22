import { load } from "../npm/load.ts";

const wasm = await load(() => typeof process !== "undefined" && process.versions?.node
  ? import("node:fs/promises").then(fs => fs.readFile(new URL("../target/tenkei-wasm/tenkei_bg.wasm", import.meta.url)))
  : undefined);

/** Append a probe relative to the end of the window starting at arrivals[0]. */
export function windowBoundarySchedule(intervalMs: number, arrivals: readonly number[], offsetMs = 1): number[] {
  if (!Number.isSafeInteger(intervalMs) || intervalMs <= 0 || !Number.isSafeInteger(offsetMs)) {
    throw new RangeError("Expected a positive integer interval and signed integer offset");
  }
  const prefix = BigUint64Array.from(arrivals, at => {
    if (!Number.isSafeInteger(at) || at < 0) throw new RangeError("Expected nonnegative integer arrivals");
    return BigInt(at);
  });
  const result = wasm.windowBoundarySchedule(BigInt(intervalMs), prefix, BigInt(offsetMs));
  if (result[result.length - 1] > BigInt(Number.MAX_SAFE_INTEGER)) throw new RangeError("Unsafe probe time");
  return Array.from(result, Number);
}

export type OracleClockOptions = {
  /** Starting Unix time, in milliseconds. */
  now?: number;
  /** Maximum number of timer callbacks run while the body is pending. */
  maxTimers?: number;
  /** Minimum delay for zero-delay timers armed during a virtual timer's host turn. Defaults to 0. */
  nestedZeroDelayMs?: 0 | 1;
  /** Optional limit on consecutive host turns spent waiting without virtual timers. */
  maxIdleTurns?: number;
  /** Inclusive virtual deadline for withOracleClock, relative to now. */
  maxElapsedMs?: number;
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

export class OracleClockDeadlineError extends Error {
  override name = "OracleClockDeadlineError";
  readonly maxElapsedMs: number;

  constructor(maxElapsedMs: number) {
    super(`The next timer exceeds the virtual deadline of ${maxElapsedMs} ms`);
    this.maxElapsedMs = maxElapsedMs;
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

export class OracleQueueTimeoutError extends Error {
  override name = "OracleQueueTimeoutError";

  readonly maxTurns: number;
  readonly producers: readonly (PromiseSettledResult<unknown> | { status: "pending" })[];

  constructor(maxTurns: number, producers: OracleQueueTimeoutError["producers"]) {
    super("Could not confirm idle state within host turn budget " + maxTurns);
    this.maxTurns = maxTurns;
    this.producers = producers.slice();
  }
}

export async function waitForIdle(
  isIdle: () => boolean,
  maxTurns: number,
  { producers = [] }: { producers?: readonly PromiseLike<unknown>[] } = {},
): Promise<number> {
  const turns = await pollIdle(isIdle, maxTurns, producers);
  if (turns === undefined) throw new Error("Could not confirm idle state within host turn budget " + maxTurns);
  return turns;
}

async function pollIdle(
  isIdle: () => boolean,
  maxTurns: number,
  producers: readonly PromiseLike<unknown>[],
): Promise<number | undefined> {
  if (!Number.isSafeInteger(maxTurns) || maxTurns < 1) {
    throw new RangeError("maxTurns must be a positive safe integer");
  }
  let submissions: Completion<void> = { kind: "returned", value: undefined };
  if (producers.length) {
    submissions = { kind: "pending" };
    Promise.all(producers).then(
      () => { submissions = { kind: "returned", value: undefined }; },
      error => { submissions = { kind: "threw", error }; },
    );
  }
  const sample = () => {
    if (submissions.kind === "threw") throw submissions.error;
    if (submissions.kind === "pending") return false;
    const idle = isIdle();
    if (typeof idle !== "boolean") throw new TypeError("isIdle must return a boolean");
    return idle;
  };
  let previous = sample();
  for (let turns = 1; turns <= maxTurns; turns++) {
    await nextHostTurn();
    const current = sample();
    if (previous && current) return turns;
    previous = current;
  }
  return undefined;
}

export async function settleQueue<T>(
  isIdle: () => boolean,
  maxTurns: number,
  producers: readonly PromiseLike<T>[],
): Promise<{ turns: number; producers: PromiseSettledResult<Awaited<T>>[] }> {
  type Result = PromiseSettledResult<Awaited<T>>;
  const outcomes: (Result | { status: "pending" })[] = Array.from(producers, () => ({ status: "pending" }));
  const settled = Promise.all(Array.from(producers, (producer, i) => Promise.resolve(producer).then(
    (value): Result => outcomes[i] = { status: "fulfilled", value },
    (reason): Result => outcomes[i] = { status: "rejected", reason },
  )));
  const turns = await pollIdle(isIdle, maxTurns, producers.length ? [settled] : []);
  if (turns === undefined) throw new OracleQueueTimeoutError(maxTurns, outcomes);
  return { turns, producers: await settled };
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

function installClock(
  { now = 0, maxTimers = 1000, nestedZeroDelayMs = 0 }: OracleClockOptions,
  scheduled: () => void,
  failed: (error: unknown) => void,
) {
  if (!Number.isSafeInteger(now) || Math.abs(now) > 8_640_000_000_000_000) {
    throw new RangeError("Oracle clock now must be a valid Unix time in milliseconds");
  }
  if (!Number.isSafeInteger(maxTimers) || maxTimers < 0) {
    throw new RangeError("Oracle clock maxTimers must be a nonnegative safe integer");
  }
  if (nestedZeroDelayMs !== 0 && nestedZeroDelayMs !== 1) {
    throw new RangeError("Oracle clock nestedZeroDelayMs must be 0 or 1");
  }
  if (inUse) throw new Error("An ambient oracle clock scope is already active");

  const original = ambientMethods.map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const);
  const timers = new wasm.OracleClock(BigInt(maxTimers));
  let timerId = 0;
  let inTimerTurn = false;
  let releasedAt: bigint | undefined;
  const elapsed = () => releasedAt ?? timers.elapsed();
  const time = () => now + Number(elapsed());
  function release() {
    if (releasedAt !== undefined) return;
    releasedAt = timers.elapsed();
    try {
      for (const [name, descriptor] of original) {
        if (descriptor) Object.defineProperty(globalThis, name, descriptor);
        else Reflect.deleteProperty(globalThis, name);
      }
    } finally {
      timers.free();
      inUse = false;
    }
  }
  function cancel(timer: unknown) {
    const id = Number(timer);
    if (releasedAt === undefined && Number.isInteger(id) && id > 0 && id <= 0xffffffff) timers.cancel(id);
  }
  const schedule = (repeat: boolean) => (callback: Function, delay = 0, ...args: unknown[]) => {
    if (releasedAt !== undefined) throw new Error("The oracle clock was released");
    if (typeof callback !== "function") throw new TypeError("Timer callback must be a function");
    const milliseconds = Math.trunc(Number(delay));
    const wait = milliseconds > 0x7fffffff ? 1 : Math.max(0, milliseconds || 0);
    timerId = timerId % 0xffffffff + 1;
    const id = timerId;
    let referenced = true;
    const handle = typeof process === "undefined" ? id : {
      [Symbol.toPrimitive]: () => id,
      [Symbol.dispose]: () => cancel(id),
      ref() { referenced = true; return this; },
      unref() { referenced = false; return this; },
      hasRef: () => referenced,
      refresh() { arm(); return this; },
    };
    function arm() {
      if (releasedAt !== undefined) return;
      timers.schedule(id, inTimerTurn && wait === 0 ? nestedZeroDelayMs : wait, repeat, () => {
        const result = callback.apply(handle, args);
        void Promise.resolve(result).catch(failed);
      });
      scheduled();
    }
    arm();
    return handle;
  };

  inUse = true;
  try {
    globalThis.Date = new Proxy(Date, {
      apply: target => new target(time()).toString(),
      construct: (target, args, ctor) => Reflect.construct(target, args.length ? args : [time()], ctor),
      get: (target, key, receiver) => key === "now" ? time : Reflect.get(target, key, receiver),
    });
    globalThis.setTimeout = schedule(false) as unknown as typeof setTimeout;
    globalThis.setInterval = schedule(true) as unknown as typeof setInterval;
    globalThis.clearTimeout = cancel;
    globalThis.clearInterval = cancel;
  } catch (error) {
    release();
    throw error;
  }

  return {
    release,
    elapsed,
    pending: () => timers.pending(),
    endTurn() { inTimerTurn = false; },
    next(until?: bigint) {
      if (releasedAt !== undefined) throw new Error("The oracle clock was released");
      let fire;
      try {
        fire = timers.next(until);
      } catch (error) {
        if (error instanceof Error && error.message === "bounded clock") throw new OracleClockLimitError(maxTimers);
        throw error;
      }
      if (!fire) return false;
      inTimerTurn = true;
      fire();
      return true;
    },
  };
}

export function useOracleClock(options: Omit<OracleClockOptions, "maxIdleTurns" | "maxElapsedMs"> = {}) {
  let failure: { error: unknown } | undefined;
  const clock = installClock(options, () => {}, error => { failure ??= { error }; });
  let advancing = false;
  async function advance(milliseconds?: number) {
    if (advancing) throw new Error("An oracle clock advance is already in progress");
    advancing = true;
    try {
      const until = milliseconds === undefined ? undefined : clock.elapsed() + BigInt(milliseconds);
      await nextHostTurn();
      while (!failure && clock.next(until)) await nextHostTurn();
      if (failure) throw failure.error;
    } finally {
      clock.endTurn();
      advancing = false;
    }
  }
  return {
    release: clock.release,
    advanceBy(milliseconds: number) {
      if (!Number.isSafeInteger(milliseconds) || milliseconds < 0) throw new RangeError("Invalid clock duration");
      return advance(milliseconds);
    },
    runAll: () => advance(),
  };
}

export async function withOracleClock<T>(
  body: () => T | PromiseLike<T>,
  options: OracleClockOptions = {},
): Promise<T> {
  const { maxIdleTurns, maxElapsedMs } = options;
  if (maxElapsedMs !== undefined && (!Number.isSafeInteger(maxElapsedMs) || maxElapsedMs < 0)) {
    throw new RangeError("Oracle clock maxElapsedMs must be a nonnegative safe integer");
  }
  const horizon = maxElapsedMs === undefined ? undefined : BigInt(maxElapsedMs);
  if (maxIdleTurns !== undefined && (!Number.isSafeInteger(maxIdleTurns) || maxIdleTurns < 0)) {
    throw new RangeError("Oracle clock maxIdleTurns must be a nonnegative safe integer");
  }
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
  const clock = installClock(options, wake, fail);
  try {
    const runBody = async (): Promise<T> => body();
    void runBody().then(value => settle({ kind: "returned", value }), fail);

    let idleTurns = 0;
    await nextHostTurn();
    while (state.completion.kind === "pending") {
      if (clock.pending()) {
        if (!clock.next(horizon) && maxElapsedMs !== undefined) throw new OracleClockDeadlineError(maxElapsedMs);
        idleTurns = 0;
      } else if (maxIdleTurns === undefined) {
        await new Promise<void>(resolve => { resume = resolve; });
      } else {
        if (idleTurns === maxIdleTurns) throw new OracleClockIdleError(maxIdleTurns);
        idleTurns++;
      }
      await nextHostTurn();
      clock.endTurn();
    }
    if (state.completion.kind === "threw") throw state.completion.error;
    return state.completion.value;
  } finally {
    clock.release();
  }
}
