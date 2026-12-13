import { IOReplayError } from "./io-error.ts";
import type { Session } from "./io-session.ts";

export function trackWebTimers(io: Pick<Session, "track" | "callback">): () => void {
  const timers = new Map<number, () => void>();
  const restore: (() => void)[] = [];
  const cancel = globalThis.clearTimeout.bind(globalThis);
  let closed = false;

  function finish(id: number) {
    const resolve = timers.get(id);
    timers.delete(id);
    resolve?.();
  }

  function schedule(repeat: boolean) {
    const start = repeat ? globalThis.setInterval : globalThis.setTimeout;
    return function (callback: unknown, delay?: number, ...args: unknown[]) {
      if (closed) throw new IOReplayError("closed", "The I/O scope ended");
      if (typeof callback !== "function") throw new TypeError("Tenkei requires a function timer callback");
      const run = function (this: unknown, ...values: unknown[]) {
        if (!repeat) finish(id);
        io.callback(() => Reflect.apply(callback, this, values), repeat ? () => clear(id) : undefined);
      };
      const id = Reflect.apply(start, globalThis, [run, delay, ...args]) as number;
      io.track(new Promise<void>(resolve => timers.set(id, resolve)));
      return id;
    };
  }

  function clear(handle?: number) {
    const id = (handle ?? 0) | 0;
    cancel(id);
    finish(id);
  }

  function dispose() {
    if (closed) return;
    closed = true;
    for (const undo of restore.reverse()) undo();
    for (const id of timers.keys()) clear(id);
  }

  const replacements = {
    setTimeout: schedule(false),
    setInterval: schedule(true),
    clearTimeout: clear,
    clearInterval: clear,
  };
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
