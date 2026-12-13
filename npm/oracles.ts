import type { OraclePropertyOptions } from "./laws.ts";
import { generateQuintActionTraces, type QuintActionSource, generateQuintTraces, type QuintHistorySource } from "../ts/quint.ts";
import { loadTenkei, traceVerdict, type Driver, type Json, type Step } from "./node.ts";
import { runRustChecks, type RustChecks } from "./rust-checks.ts";
import type { NodeIOOptions } from "../ts/node-io.ts";
import type { IOContext } from "../ts/io.ts";
import { captureFailure, defaultSettleTimeoutMs, recordingReplay, runHistory, type FailureCapture, type Recording } from "./recording.ts";

export * from "./laws.ts";
export * from "./controls.ts";
export type { FailureCapture, Recording } from "./recording.ts";
export { runRustChecks, type RustChecks } from "./rust-checks.ts";
export { verifyKani } from "./kani.ts";
export { recordNodeIO, replayNodeIO, type NodeIOOptions } from "../ts/node-io.ts";
export { recordIO, replayIO, type IOOptions } from "../ts/io.ts";
export { proveAnneal, proveExpanded } from "./anneal.ts";
export { generateQuintTraces, verifyQuint, createQuintModel } from "../ts/quint.ts";

type Plan = { index: number; steps: Step[] };
type Checks = Pick<OraclePropertyOptions<Plan, Json[]>, "histories" | "label" | "model" | "driver" | "check" | "quintSteps">;

type HistoryInput = QuintHistorySource | QuintActionSource | { trace: string; seed?: string };
type Source =
  | { source: HistoryInput; capture?: never; createDriver: () => Driver | Promise<Driver> }
  | { source: HistoryInput; capture: FailureCapture; createDriver: (io: IOContext) => Driver | Promise<Driver> }
  | {
      recording: Recording;
      capture?: never;
      createDriver: (io: IOContext) => Driver | Promise<Driver>;
    } & NodeIOOptions;

function recordedDriver(input: Extract<Source, { recording: Recording }>) {
  const playback = recordingReplay(input.recording);
  const { workerMemory, settleTimeoutMs = defaultSettleTimeoutMs } = input;
  return (run: (driver: Driver) => Promise<void>) =>
    playback(input.recording.tape, async io => run(await input.createDriver(io)), { workerMemory, settleTimeoutMs });
}

export async function quintChecks(input: Source & RustChecks & { id: string }) {
  if ("recording" in input && input.recording?.law !== input.id) {
    throw new Error("Expected a Tenkei recording for the requested law");
  }
  if ("recording" in input && input.capture) throw new Error("Cannot capture during offline replay");
  const playback = "recording" in input ? recordedDriver(input) : undefined;
  const rust = await runRustChecks(input);
  const wasm = await loadTenkei();
  const traces = "recording" in input ? [input.recording.trace]
    : "trace" in input.source ? [input.source.trace]
    : "actions" in input.source ? await generateQuintActionTraces(wasm, input.source)
    : await generateQuintTraces(input.source);
  const histories: Plan[] = traces.map((trace, index) => ({
    index: "recording" in input ? input.recording.failure?.historyIndex ?? index : index,
    steps: JSON.parse(wasm.parseTrace(trace)),
  }));
  const checks: Checks = {
    histories,
    quintSteps: ({ steps }) => steps,
    label: ({ index }) => `Quint history ${index + 1}`,
    model: ({ steps }) => steps.map(step => step.expected),
    async driver({ index, steps }, observe) {
      if (input.capture) {
        const history = { law: input.id, trace: traces[index], historyIndex: index, seed: input.source.seed ?? "1" };
        return captureFailure(input.capture, history,
          io => runHistory(wasm, input.id, steps, () => input.createDriver(io), observe));
      }
      async function run(drive: Driver) {
        for (const [index, step] of steps.entries()) {
          observe(String(index), await drive(structuredClone(step.command)));
        }
      }
      if ("recording" in input) return playback!(run);
      return run(await input.createDriver());
    },
    check: (_, observations, expected) => traceVerdict(wasm, input.id, expected, observations),
  };
  return { checks, ...rust };
}

export { quintConformance } from "./conformance.ts";
