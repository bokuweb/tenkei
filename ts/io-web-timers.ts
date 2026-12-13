import { IOReplayError } from "./io-error.ts";
import type { Session } from "./io-session.ts";

type TimerSession = Pick<Session, "track" | "callback">;

function handles(io: TimerSession, cancel: (id: number) => void, unsigned: boolean) {
  const pending = new Map<number, () => void>();
  let closed = false;

  function finish(id: number) {
    const resolve = pending.get(id);
    pending.delete(id);
    resolve?.();
  }

  function schedule(start: Function, repeat = false) {
    return function (callback: unknown, ...args: unknown[]) {
      if (closed) throw new IOReplayError("closed", "The I/O scope ended");
      if (typeof callback !== "function") throw new TypeError("Tenkei requires a function timer callback");
      const run = function (this: unknown, ...values: unknown[]) {
        if (!pending.has(id)) return;
        if (!repeat) finish(id);
        io.callback(() => Reflect.apply(callback, this, values), repeat ? () => clear(id) : undefined);
      };
      const id = Reflect.apply(start, globalThis, [run, ...args]) as number;
      io.track(new Promise<void>(resolve => pending.set(id, resolve)));
      return id;
    };
  }

  function clear(handle = 0) {
    const id = unsigned ? handle >>> 0 : handle | 0;
    cancel(id);
    finish(id);
  }

  function dispose() {
    closed = true;
    for (const id of pending.keys()) clear(id);
  }

  return { schedule, clear, dispose };
}

export function trackWebTimers(io: TimerSession): () => void {
  const restore: (() => void)[] = [];
  const timers = handles(io, globalThis.clearTimeout.bind(globalThis), false);
  const groups = [timers];
  const replacements: Record<string, Function> = {
    setTimeout: timers.schedule(globalThis.setTimeout),
    setInterval: timers.schedule(globalThis.setInterval, true),
    clearTimeout: timers.clear,
    clearInterval: timers.clear,
  };
  for (const [request, cancel] of [
    ["requestAnimationFrame", "cancelAnimationFrame"],
    ["requestIdleCallback", "cancelIdleCallback"],
  ] as const) {
    if (typeof globalThis[request] !== "function" || typeof globalThis[cancel] !== "function") continue;
    const group = handles(io, globalThis[cancel].bind(globalThis), true);
    groups.push(group);
    replacements[request] = group.schedule(globalThis[request]);
    replacements[cancel] = group.clear;
  }

  function dispose() {
    for (const undo of restore.reverse()) undo();
    for (const group of groups) group.dispose();
  }

  try {
    for (const [key, value] of Object.entries(replacements)) {
      const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
      Object.defineProperty(globalThis, key, {
        configurable: descriptor?.configurable ?? true,
        enumerable: descriptor?.enumerable ?? true,
        writable: descriptor?.writable ?? true,
        value,
      });
      restore.push(() => {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      });
    }
    return dispose;
  } catch (error) {
    dispose();
    throw error;
  }
}
