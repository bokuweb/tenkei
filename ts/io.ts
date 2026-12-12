import { recordSession, replaySession, type IOContext, type IOTape } from "./io-session.ts";

export { IOReplayError, type IOCodec, type IOContext, type IOTape } from "./io-session.ts";

export function recordIO<T>(driver: (io: IOContext) => T | PromiseLike<T>): Promise<{ value: T; tape: IOTape }> {
  return recordSession(driver);
}

export function replayIO<T>(tape: unknown, driver: (io: IOContext) => T | PromiseLike<T>): Promise<T> {
  return replaySession(tape, driver);
}
