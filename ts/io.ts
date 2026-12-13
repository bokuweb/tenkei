import { IOReplayError, recordSession, replaySession, type IOContext, type IOOptions, type IOTape, type Session } from "./io-session.ts";
import { trackWebSignals } from "./io-web-signals.ts";
import { trackWebTimers } from "./io-web-timers.ts";

export { IOReplayError, type IOCodec, type IOContext, type IOOptions, type IOTape } from "./io-session.ts";

export type WebIOOptions = (IOOptions & { timers?: never }) | { timers: "realm"; settleTimeoutMs: number };
type Driver<T> = (io: IOContext) => T | PromiseLike<T>;

function webDriver<T>(driver: Driver<T>, options: WebIOOptions) {
  return async (io: Session) => {
    if (options.timers === undefined) return io.run(() => driver(io));
    if (options.timers !== "realm" || options.settleTimeoutMs === undefined ||
        typeof self === "undefined" || self !== globalThis || (typeof process !== "undefined" && process.versions?.node)) {
      throw new IOReplayError("invalid", "Realm timers require a dedicated browser page or worker and settleTimeoutMs");
    }
    const restoreTimers = trackWebTimers(io);
    try {
      const restoreSignals = trackWebSignals(io);
      try {
        return await io.run(() => driver(io));
      } finally {
        restoreSignals();
      }
    } finally {
      restoreTimers();
    }
  };
}

export function recordIO<T>(driver: Driver<T>, options: WebIOOptions = {}): Promise<{ value: T; tape: IOTape }> {
  return recordSession(webDriver(driver, options), options);
}

export function replayIO<T>(tape: unknown, driver: Driver<T>, options: WebIOOptions = {}): Promise<T> {
  return replaySession(tape, webDriver(driver, options), options);
}
