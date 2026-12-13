import { recordSession, replaySession, type IOContext, type IOOptions, type IOTape } from "./io-session.ts";

export { IOReplayError, type IOCodec, type IOContext, type IOOptions, type IOTape } from "./io-session.ts";

export function recordIO<T>(driver: (io: IOContext) => T | PromiseLike<T>, options: IOOptions = {}): Promise<{ value: T; tape: IOTape }> {
  return recordSession(io => io.run(() => driver(io)), options);
}

export function replayIO<T>(tape: unknown, driver: (io: IOContext) => T | PromiseLike<T>, options: IOOptions = {}): Promise<T> {
  return replaySession(tape, io => io.run(() => driver(io)), options);
}
