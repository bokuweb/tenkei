export function trackTimeoutSignals(
  owned: () => boolean,
  watch: (signal: AbortSignal) => () => void,
): () => void {
  const { timeout, any } = AbortSignal;
  if (!timeout) return () => {};
  const signals = new Map<AbortSignal, () => void>();
  function observe(signal: AbortSignal) {
    if (!signal.aborted) signals.set(signal, watch(signal));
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
    if (typeof any === "function") AbortSignal.any = combine;
  } catch (error) {
    AbortSignal.timeout = timeout;
    throw error;
  }
  return () => {
    AbortSignal.timeout = timeout;
    if (typeof any === "function") AbortSignal.any = any;
    for (const dispose of signals.values()) dispose();
    signals.clear();
  };
}
