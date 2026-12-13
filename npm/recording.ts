import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Driver, Json, Mismatch, OracleBindings, Step } from "../ts/index.ts";
import { encodeObservation } from "../ts/json.ts";
import { recordIO, replayIO, type IOContext, type IOOptions, type IOTape } from "../ts/io.ts";
import { recordNodeSession, replayNodeIO, type NodeIOOptions, type NodeIOTape } from "../ts/node-io.ts";

type DriverException = { step: number | "setup" | "callback"; name: string; message: string };
type GeneratedFailure = { source?: never; historyIndex: number; seed: string } & (
  | { mismatch: Mismatch; exception?: never }
  | { exception: DriverException; mismatch?: never }
);

type Failure = GeneratedFailure | {
  source: "itf";
  exception: DriverException & { step: number | "callback" };
  historyIndex?: never;
  seed?: never;
  mismatch?: never;
};

export type Recording = {
  law: string;
  trace: string;
  failure?: Failure;
} & (
  | { version: 1; tape: IOTape }
  | { version: 2; tape: NodeIOTape }
);

export const defaultSettleTimeoutMs = 5000;

export type FailureCapture = { directory: string } & IOOptions & (
  | { mode: "web" }
  | { mode: "node" } & NodeIOOptions
);

function validFailure(failure: Failure, law: string, version: Recording["version"]) {
  if (failure?.source === "itf") {
    if (failure.historyIndex !== undefined || failure.seed !== undefined ||
        !failure.exception) return false;
  } else if (failure?.source !== undefined || !Number.isSafeInteger(failure?.historyIndex) ||
      failure.historyIndex < 0 || typeof failure.seed !== "string") return false;
  const { mismatch, exception } = failure;
  if (exception === undefined) {
    return mismatch?.law === law && Number.isSafeInteger(mismatch.step) && mismatch.step >= 0;
  }
  if (mismatch !== undefined || typeof exception?.name !== "string" || typeof exception.message !== "string") return false;
  if (exception.step === "callback") return version === 2;
  if (exception.step === "setup") return failure.source !== "itf";
  return Number.isSafeInteger(exception.step) && exception.step >= 0;
}

export function recordingReplay(recording: Recording) {
  if ((recording?.version !== 1 && recording?.version !== 2) ||
      recording.tape?.version !== recording.version ||
      typeof recording.law !== "string" || !recording.law.trim() || typeof recording.trace !== "string") {
    throw new Error("Invalid Tenkei recording");
  }
  const failure = recording.failure;
  if (failure !== undefined && !validFailure(failure, recording.law, recording.version)) {
    throw new Error("Invalid Tenkei failure metadata");
  }
  return recording.version === 2 ? replayNodeIO : replayIO;
}

type HistoryResult =
  | { step: DriverException["step"]; error: unknown }
  | { steps: number; mismatch: Mismatch | null };

export async function runHistory(wasm: OracleBindings, law: string, steps: Step[],
  createDriver: () => Driver | Promise<Driver>,
  observe?: (checkpoint: string, value: Json) => void): Promise<HistoryResult> {
  let drive: Driver;
  try {
    drive = await createDriver();
  } catch (error) {
    return { error, step: "setup" };
  }
  const actual: Json[] = [];
  for (const [index, step] of steps.entries()) {
    const command = structuredClone(step.command);
    let value: Json;
    try {
      value = await drive(command);
    } catch (error) {
      return { error, step: index };
    }
    actual.push(structuredClone(value));
    observe?.(String(index), value);
  }
  const expected = steps.map(step => step.expected);
  const mismatch: Mismatch | null = JSON.parse(wasm.compareObservations(
    JSON.stringify({ law, expected, actual }, encodeObservation),
  ));
  return { steps: mismatch?.step ?? steps.length - 1, mismatch };
}

export function describeException(step: DriverException["step"], error: unknown): DriverException {
  try {
    if (error instanceof Error) return { step, name: String(error.name), message: String(error.message) };
    return { step, name: typeof error, message: String(error) };
  } catch {
    return { step, name: typeof error, message: "Unprintable thrown value" };
  }
}

export async function captureFailure(options: FailureCapture,
  history: { law: string; trace: string; historyIndex: number; seed: string },
  run: (io: IOContext) => Promise<HistoryResult>) {
  const { law, trace, historyIndex, seed } = history;
  if (typeof trace !== "string") throw new Error("Unknown Quint history for recording");
  if (!options.directory?.trim() || (options.mode !== "web" && options.mode !== "node")) {
    throw new Error("Expected a failure directory and web or node capture mode");
  }
  const { settleTimeoutMs = defaultSettleTimeoutMs } = options;
  const { value, tape } = options.mode === "node"
    ? await recordNodeSession<HistoryResult>(run, { workerMemory: options.workerMemory, settleTimeoutMs },
      (result, error) => "error" in result ? result : { step: "callback", error })
    : await recordIO(run, { settleTimeoutMs });
  let failure: GeneratedFailure;
  if ("error" in value) {
    failure = { historyIndex, seed, exception: describeException(value.step, value.error) };
  } else {
    if (!value.mismatch) return;
    failure = { historyIndex, seed, mismatch: value.mismatch };
  }
  try {
    await mkdir(options.directory, { recursive: true, mode: 0o700 });
    const file = join(options.directory, `history-${historyIndex}-${randomUUID()}.json`);
    await writeFile(file, JSON.stringify({ version: tape.version, law, trace, tape, failure }), { flag: "wx", mode: 0o600 });
  } catch (writeError) {
    if (!("error" in value)) throw writeError;
    throw new AggregateError([value.error, writeError], "Driver failed and Tenkei could not save its recording");
  }
  if ("error" in value) throw value.error;
}
