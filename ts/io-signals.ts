export type SignalKind = "manual" | "timed";

export function trackSignals(
  owned: () => boolean,
  watch: (signal: AbortSignal, kind: SignalKind) => () => void,
): () => void {
  const Controller = globalThis.AbortController;
  const getSignal = Object.getOwnPropertyDescriptor(Controller.prototype, "signal")?.get;
  const { timeout, any } = AbortSignal;
  const signals = new Map<AbortSignal, { kind: SignalKind; dispose: () => void }>();
  const restore: (() => void)[] = [];
  let closed = false;

  function observe(signal: AbortSignal, kind: SignalKind) {
    if (!closed && !signal.aborted) signals.set(signal, { kind, dispose: watch(signal, kind) });
    return signal;
  }

  const combine: typeof AbortSignal.any = function(this: typeof AbortSignal, sources) {
    if (!owned() || !sources || typeof sources !== "object" || !(Symbol.iterator in sources)) {
      return any.call(this, sources);
    }
    const inputs = [...sources];
    const signal = any.call(this, inputs);
    if (inputs.some(input => signals.get(input)?.kind === "timed")) return observe(signal, "timed");
    return inputs.some(input => signals.has(input)) ? observe(signal, "manual") : signal;
  };

  function dispose() {
    closed = true;
    for (const undo of restore.reverse()) undo();
    for (const entry of signals.values()) entry.dispose();
    signals.clear();
  }

  try {
    globalThis.AbortController = new Proxy(Controller, {
      construct(target, args, newTarget) {
        const controller = Reflect.construct(target, args, newTarget);
        if (!closed && owned()) observe(getSignal ? getSignal.call(controller) : controller.signal, "manual");
        return controller;
      },
    });
    restore.push(() => { globalThis.AbortController = Controller; });
    if (typeof timeout === "function") {
      AbortSignal.timeout = function(ms) {
        const signal = timeout.call(this, ms);
        return owned() ? observe(signal, "timed") : signal;
      };
      restore.push(() => { AbortSignal.timeout = timeout; });
    }
    if (typeof any === "function") {
      AbortSignal.any = combine;
      restore.push(() => { AbortSignal.any = any; });
    }
    return dispose;
  } catch (error) {
    dispose();
    throw error;
  }
}
