import type { Driver, Json, Mismatch, OracleBindings, Step } from "./index.ts";
import { encodeObservation } from "./json.ts";

export type Transition = { from: Json; command: Json; to: Json };
export type Coverage<T> = { ids: string[]; total: number; matched: number; missing: T[]; unexpected: T[] };
export type ConformanceReport = {
  law: string; histories: number; historyIds: string[]; matched: number;
  states: Coverage<Json>; transitions: Coverage<Transition>;
  divergences: { history: number; command: Json; mismatch: Mismatch; driverError?: string }[];
};
type Bindings = OracleBindings & { checkConformance(source: string): string };
export type Execution = { steps: Step[]; observations: Json[] };

export function compareExecutions(
  wasm: Pick<Bindings, "checkConformance">, law: string, executions: Execution[], reference: Step[][] = [],
): ConformanceReport {
  return JSON.parse(wasm.checkConformance(JSON.stringify({ law, executions, reference }, encodeObservation)));
}

export async function checkConformance(wasm: Bindings, options: {
  law: string;
  histories: Step[][];
  reference?: Step[][];
  createDriver: () => Driver | Promise<Driver>;
}): Promise<ConformanceReport> {
  const { law, histories, createDriver, reference = [] } = options;
  if (!law.trim() || !histories.length || histories.concat(reference).some(steps => !steps.length)) {
    throw Error("Expected a law and nonempty histories");
  }
  const executions: Execution[] = [];
  const errors = new Map<number, string>();
  for (const steps of histories) {
    const drive = await createDriver();
    const observations: Json[] = [];
    for (const { command, expected } of steps) {
      const input = structuredClone(command);
      let actual: Json;
      try {
        actual = await drive(input);
      } catch (error) {
        errors.set(executions.length, error instanceof Error ? error.message : String(error));
        break;
      }
      const pair = JSON.stringify({ law, expected: [expected], actual: [actual] }, encodeObservation);
      observations.push(JSON.parse(pair).actual[0]);
      if (JSON.parse(wasm.compareObservations(pair)) !== null) break;
    }
    executions.push({ steps, observations });
  }
  const report = compareExecutions(wasm, law, executions, reference);
  for (const divergence of report.divergences) {
    const message = errors.get(divergence.history);
    if (message !== undefined) divergence.driverError = message;
  }
  return report;
}
