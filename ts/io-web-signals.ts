import type { Session } from "./io-session.ts";
import { trackSignals, type SignalKind } from "./io-signals.ts";

type SignalSession = Pick<Session, "track" | "callback">;
type Listener = EventListenerOrEventListenerObject;
type Handler = AbortSignal["onabort"];

function watch(signal: AbortSignal, kind: SignalKind, io: SignalSession, any: typeof AbortSignal.any) {
  const { addEventListener: add, removeEventListener: remove } = EventTarget.prototype;
  const onabort = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "onabort")!;
  const capture = new Map<Listener, () => void>();
  const bubble = new Map<Listener, () => void>();
  let handler: Handler = null;
  let finish: (() => void) | undefined;

  function update() {
    if (signal.aborted || (!capture.size && !bubble.size && !handler)) {
      finish?.();
      finish = undefined;
    } else if (kind === "timed" && !finish) {
      io.track(new Promise<void>(resolve => { finish = resolve; }));
    }
  }

  Object.defineProperties(signal, {
    addEventListener: {
      configurable: true, writable: true,
      value(this: AbortSignal, type: string, listener: Listener, options?: boolean | AddEventListenerOptions) {
        if (this !== signal || type !== "abort" || !listener || signal.aborted ||
            (typeof listener !== "function" && typeof listener !== "object")) {
          return add.call(this, type, listener, options);
        }
        const settings = typeof options === "boolean" ? { capture: options } : options;
        const { capture: capturing = false, once, passive, signal: cancel } = settings ?? {};
        const listeners = capturing ? capture : bubble;
        if (listeners.has(listener) || cancel?.aborted) return;
        // Native removal bypasses removeEventListener and other listeners can stop event propagation.
        const cancellation = cancel && any ? any.call(AbortSignal, [cancel]) : cancel;
        function detach() {
          remove.call(signal, "abort", bound, { capture: capturing });
          if (cancellation) remove.call(cancellation, "abort", detach);
          listeners.delete(listener);
          update();
        }
        function bound(event: Event) {
          if (once) detach();
          io.callback(() => {
            if (typeof listener === "function") return listener.call(signal, event);
            return listener.handleEvent(event);
          });
        }
        add.call(signal, type, bound, { capture: capturing, once, passive, signal: cancel });
        listeners.set(listener, detach);
        if (cancellation) add.call(cancellation, "abort", detach, { once: true });
        update();
      },
    },
    removeEventListener: {
      configurable: true, writable: true,
      value(this: AbortSignal, type: string, listener: Listener, options?: boolean | EventListenerOptions) {
        if (this !== signal || type !== "abort") return remove.call(this, type, listener, options);
        const capturing = typeof options === "boolean" ? options : options?.capture;
        const detach = (capturing ? capture : bubble).get(listener);
        if (detach) detach();
        else remove.call(signal, type, listener, options);
      },
    },
    onabort: {
      configurable: true,
      get() { return handler ?? onabort.get!.call(signal); },
      set(value: Handler) {
        handler = typeof value === "function" && !signal.aborted ? value : null;
        const current = handler;
        onabort.set!.call(signal, current
          ? (event: Event) => io.callback(() => current.call(signal, event))
          : value);
        update();
      },
    },
  });
  add.call(signal, "abort", update, true);

  return () => {
    for (const key of ["addEventListener", "removeEventListener", "onabort"]) Reflect.deleteProperty(signal, key);
    remove.call(signal, "abort", update, { capture: true });
    for (const detach of capture.values()) detach();
    for (const detach of bubble.values()) detach();
    if (handler) onabort.set!.call(signal, null);
    finish?.();
  };
}

export function trackWebSignals(io: SignalSession): () => void {
  const { any } = AbortSignal;
  return trackSignals(() => true, (signal, kind) => watch(signal, kind, io, any));
}
