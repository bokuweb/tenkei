import type { OraclePropertyOptions } from "@tanstack/oracles";
import { generateQuintTraces, type QuintHistorySource } from "../ts/quint.ts";
import { loadTenkei, traceVerdict, type Driver, type Json, type Step } from "./node.ts";
import { proveAnneal } from "./anneal.ts";

export * from "@tanstack/oracles";
export { proveAnneal } from "./anneal.ts";
export { generateQuintTraces, verifyQuint, createQuintModel } from "../ts/quint.ts";

type Plan = { index: number; steps: Step[] };
type Checks = Pick<OraclePropertyOptions<Plan, Json[]>, "histories" | "label" | "model" | "driver" | "check">;

export async function quintChecks(input: {
  id: string;
  source: QuintHistorySource;
  createDriver: () => Driver | Promise<Driver>;
  proof?: { request: string; tenkei: string; wholeCrate?: boolean };
}) {
  const receipt = input.proof && await proveAnneal(input.proof.request, input.proof);
  const wasm = await loadTenkei();
  const traces = await generateQuintTraces(input.source);
  const histories: Plan[] = traces.map((trace, index) => ({
    index, steps: JSON.parse(wasm.parseTrace(trace)),
  }));
  const checks: Checks = {
    histories,
    label: ({ index }) => `Quint history ${index + 1}`,
    model: ({ steps }) => steps.map(step => step.expected),
    async driver({ steps }, observe) {
      const drive = await input.createDriver();
      for (const [index, step] of steps.entries()) {
        observe(String(index), await drive(structuredClone(step.command)));
      }
    },
    check: (_, observations, expected) => traceVerdict(wasm, input.id, expected, observations),
  };
  return { checks, receipt };
}
