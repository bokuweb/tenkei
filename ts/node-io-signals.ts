import { AsyncLocalStorage } from "node:async_hooks";
import { getEventListeners } from "node:events";
import { getCallSites } from "node:util";
import type { Session } from "./io-session.ts";

type SignalSession = Pick<Session, "track" | "callback">;
type Listener = EventListenerOrEventListenerObject;
type Handler = AbortSignal["onabort"];

function watch(signal: AbortSignal, owned: () => boolean, io: SignalSession) {
  const { addEventListener: add, removeEventListener: remove } = signal;
  const onabort = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "onabort")!;
  const listeners = new Map<Listener, EventListener>();
  let handler: Handler = null;
  let finish: (() => void) | undefined;

  function update() {
    const registered = getEventListeners(signal, "abort");
    for (const [listener, bound] of listeners) {
      if (!registered.includes(bound)) listeners.delete(listener);
    }
    if (signal.aborted || (!listeners.size && !handler)) {
      finish?.();
    } else if (!finish) {
      io.track(new Promise<void>(resolve => {
        finish = () => {
          finish = undefined;
          resolve();
        };
      }));
    }
  }

  add.call(signal, "abort", update);
  Object.defineProperties(signal, {
    addEventListener: {
      configurable: true, writable: true,
      value(this: AbortSignal, type: string, listener: Listener, options?: boolean | AddEventListenerOptions) {
        if (this !== signal || type !== "abort" || !listener || signal.aborted || !owned() ||
            (typeof listener !== "function" && typeof listener !== "object")) {
          return add.call(this, type, listener, options);
        }
        const caller = getCallSites(2, { sourceMap: false })[1]?.scriptName;
        if (caller?.startsWith("node:") && caller !== "node:events") {
          return add.call(this, type, listener, options);
        }
        const bound = listeners.get(listener) ?? AsyncLocalStorage.bind((event: Event) => io.callback(() => {
          if (typeof listener === "function") return listener.call(signal, event);
          return listener.handleEvent(event);
        }));
        add.call(signal, type, bound, options);
        listeners.set(listener, bound);
        update();
      },
    },
    removeEventListener: {
      configurable: true, writable: true,
      value(this: AbortSignal, type: string, listener: Listener, options?: boolean | EventListenerOptions) {
        if (this !== signal || type !== "abort" || !listener) return remove.call(this, type, listener, options);
        remove.call(signal, type, listeners.get(listener) ?? listener, options);
        update();
      },
    },
    onabort: {
      configurable: true,
      get() { return handler ?? onabort.get!.call(signal); },
      set(value: Handler) {
        handler = typeof value === "function" && owned() && !signal.aborted ? value : null;
        const current = handler;
        onabort.set!.call(signal, current
          ? AsyncLocalStorage.bind((event: Event) => io.callback(() => current.call(signal, event)))
          : value);
        update();
      },
    },
  });

  return () => {
    for (const key of ["addEventListener", "removeEventListener", "onabort"]) Reflect.deleteProperty(signal, key);
    remove.call(signal, "abort", update);
    finish?.();
    for (const bound of listeners.values()) {
      remove.call(signal, "abort", bound);
      remove.call(signal, "abort", bound, { capture: true });
    }
    if (handler) onabort.set!.call(signal, null);
  };
}

export function trackDriverSignals(owned: () => boolean, io: SignalSession): () => void {
  const { timeout, any } = AbortSignal;
  const signals = new Map<AbortSignal, () => void>();
  function observe(signal: AbortSignal) {
    if (!signal.aborted) signals.set(signal, watch(signal, owned, io));
    return signal;
  }

  AbortSignal.timeout = function(ms) {
    const signal = timeout.call(this, ms);
    return owned() ? observe(signal) : signal;
  };
  const combine: typeof AbortSignal.any = function(this: typeof AbortSignal, sources) {
    if (!owned() || !sources || typeof sources !== "object" || !(Symbol.iterator in sources)) {
      return any.call(this, sources);
    }
    const inputs = [...sources];
    const signal = any.call(this, inputs);
    return inputs.some(input => signals.has(input)) ? observe(signal) : signal;
  };
  try {
    AbortSignal.any = combine;
  } catch (error) {
    AbortSignal.timeout = timeout;
    throw error;
  }
  return () => {
    AbortSignal.timeout = timeout;
    AbortSignal.any = any;
    for (const dispose of signals.values()) dispose();
    signals.clear();
  };
}
