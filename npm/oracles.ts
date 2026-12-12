import type { OraclePropertyOptions } from "@tanstack/oracles";
import { generateQuintTraces, type QuintHistorySource } from "../ts/quint.ts";
import { loadTenkei, traceVerdict, type Driver, type Json, type Step } from "./node.ts";
import { verifyKani, type KaniCheck } from "./kani.ts";
import type { NodeIOOptions } from "../ts/node-io.ts";
import type { IOContext } from "../ts/io.ts";
import { recordingReplay, type Recording } from "./recording.ts";
import { proveAnneal, proveExpanded, type AnnealRequest, type ExpandedCheck } from "./anneal.ts";

export * from "@tanstack/oracles";
export { verifyKani } from "./kani.ts";
export { recordNodeIO, replayNodeIO, type NodeIOOptions } from "../ts/node-io.ts";
export { recordIO, replayIO } from "../ts/io.ts";
export { proveAnneal, proveExpanded } from "./anneal.ts";
export { generateQuintTraces, verifyQuint, createQuintModel } from "../ts/quint.ts";

type Plan = { index: number; steps: Step[] };
type Checks = Pick<OraclePropertyOptions<Plan, Json[]>, "histories" | "label" | "model" | "driver" | "check">;

type Source =
  | { source: QuintHistorySource; createDriver: () => Driver | Promise<Driver> }
  | {
      recording: Recording;
      workerMemory?: NodeIOOptions["workerMemory"];
      createDriver: (io: IOContext) => Driver | Promise<Driver>;
    };

function recordedDriver(input: Extract<Source, { recording: Recording }>) {
  const playback = recordingReplay(input.recording);
  return (run: (driver: Driver) => Promise<void>) =>
    playback(input.recording.tape, async io => run(await input.createDriver(io)), { workerMemory: input.workerMemory });
}

export async function quintChecks(input: Source & {
  id: string;
  kani?: KaniCheck;
  expandedProof?: ExpandedCheck;
  proof?: { request: AnnealRequest; tenkei: string; wholeCrate?: boolean };
}) {
  if ("recording" in input && input.recording?.law !== input.id) {
    throw new Error("Expected a Tenkei recording for the requested law");
  }
  const driveHistory = "recording" in input
    ? recordedDriver(input) : async (run: (driver: Driver) => Promise<void>) => run(await input.createDriver());
  const kani = input.kani && await verifyKani(input.kani);
  const receipt = input.proof && await proveAnneal(input.proof.request, input.proof);
  const expansion = input.expandedProof && await proveExpanded(input.expandedProof);
  const wasm = await loadTenkei();
  const traces = "recording" in input ? [input.recording.trace] : await generateQuintTraces(input.source);
  const histories: Plan[] = traces.map((trace, index) => ({
    index, steps: JSON.parse(wasm.parseTrace(trace)),
  }));
  const checks: Checks = {
    histories,
    label: ({ index }) => `Quint history ${index + 1}`,
    model: ({ steps }) => steps.map(step => step.expected),
    async driver({ steps }, observe) {
      async function run(drive: Driver) {
        for (const [index, step] of steps.entries()) {
          observe(String(index), await drive(structuredClone(step.command)));
        }
      }
      return driveHistory(run);
    },
    check: (_, observations, expected) => traceVerdict(wasm, input.id, expected, observations),
  };
  return { checks, receipt, kani, expansion };
}
