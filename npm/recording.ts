import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Driver, Json, Mismatch, OracleBindings, Step } from "../ts/index.ts";
import { encodeObservation } from "../ts/json.ts";
import { recordIO, replayIO, type IOContext, type IOTape } from "../ts/io.ts";
import { recordNodeIO, replayNodeIO, type NodeIOOptions, type NodeIOTape } from "../ts/node-io.ts";

export type Recording = {
  law: string;
  trace: string;
  failure?: { historyIndex: number; seed: string; mismatch: Mismatch };
} & (
  | { version: 1; tape: IOTape }
  | { version: 2; tape: NodeIOTape }
);

export type FailureCapture = { directory: string } & (
  | { mode: "web" }
  | { mode: "node" } & NodeIOOptions
);

export function recordingReplay(recording: Recording) {
  if ((recording?.version !== 1 && recording?.version !== 2) ||
      recording.tape?.version !== recording.version ||
      typeof recording.law !== "string" || !recording.law.trim() || typeof recording.trace !== "string") {
    throw new Error("Invalid Tenkei recording");
  }
  const failure = recording.failure;
  if (failure !== undefined && (!Number.isSafeInteger(failure?.historyIndex) || failure.historyIndex < 0 ||
      typeof failure.seed !== "string" || failure.mismatch?.law !== recording.law ||
      !Number.isSafeInteger(failure.mismatch.step) || failure.mismatch.step < 0)) {
    throw new Error("Invalid Tenkei failure metadata");
  }
  return recording.version === 2 ? replayNodeIO : replayIO;
}

export async function runHistory(wasm: OracleBindings, law: string, steps: Step[], drive: Driver,
  observe?: (checkpoint: string, value: Json) => void) {
  const actual: Json[] = [];
  for (const [index, step] of steps.entries()) {
    const value = await drive(structuredClone(step.command));
    actual.push(structuredClone(value));
    observe?.(String(index), value);
  }
  const expected = steps.map(step => step.expected);
  const mismatch: Mismatch | null = JSON.parse(wasm.compareObservations(
    JSON.stringify({ law, expected, actual }, encodeObservation),
  ));
  return { steps: mismatch?.step ?? steps.length - 1, mismatch };
}

export async function captureFailure(options: FailureCapture,
  history: { law: string; trace: string; historyIndex: number; seed: string },
  run: (io: IOContext) => Promise<{ mismatch: Mismatch | null }>) {
  const { law, trace, historyIndex, seed } = history;
  if (typeof trace !== "string") throw new Error("Unknown Quint history for recording");
  if (!options.directory?.trim() || (options.mode !== "web" && options.mode !== "node")) {
    throw new Error("Expected a failure directory and web or node capture mode");
  }
  const { value, tape } = options.mode === "node" ? await recordNodeIO(run, options) : await recordIO(run);
  if (!value.mismatch) return;
  const failure = { historyIndex, seed, mismatch: value.mismatch };
  await mkdir(options.directory, { recursive: true, mode: 0o700 });
  const file = join(options.directory, `history-${historyIndex}-${randomUUID()}.json`);
  await writeFile(file, JSON.stringify({ version: tape.version, law, trace, tape, failure }), { flag: "wx", mode: 0o600 });
}
