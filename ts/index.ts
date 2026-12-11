export type Json =
  | null
  | boolean
  | number
  | string
  | Json[]
  | { [key: string]: Json };

export type Step = { command: Json; expected: Json };
export type Mismatch = {
  law: string;
  step: number;
  path: string;
  expected?: Json;
  actual?: Json;
};

export type OracleBindings = {
  parseTrace(source: string): string;
  compareObservations(source: string): string;
};

export type CounterexampleBindings = Pick<OracleBindings, "compareObservations"> & {
  parseCounterexampleTrace(source: string, unitPaths: string): string;
};

export type Driver = (command: Json) => Json | Promise<Json>;

function encodeObservation(_key: string, entry: unknown): unknown {
  if (entry === undefined || typeof entry === "function" || typeof entry === "symbol") {
    throw new Error("The driver returned a non-JSON observation");
  }
  if (typeof entry === "number" &&
      (!Number.isFinite(entry) || (Number.isInteger(entry) && !Number.isSafeInteger(entry)))) {
    throw new Error("The driver returned a number that JSON cannot preserve");
  }
  return entry;
}

export async function replay(
  bindings: OracleBindings,
  law: string,
  source: string,
  drive: Driver,
): Promise<{ steps: number; mismatch: Mismatch | null }> {
  return replaySteps(bindings, law, JSON.parse(bindings.parseTrace(source)), drive);
}

/** Check model-checker ITF whose states expose command and observation. */
export async function replayCounterexample(
  bindings: CounterexampleBindings,
  law: string,
  source: string,
  drive: Driver,
  unitPaths: readonly string[] = [],
): Promise<{ steps: number; mismatch: Mismatch | null }> {
  const trace: Step[] = JSON.parse(bindings.parseCounterexampleTrace(source, JSON.stringify(unitPaths)));
  return replaySteps(bindings, law, trace, drive);
}

async function replaySteps(
  bindings: Pick<OracleBindings, "compareObservations">,
  law: string,
  trace: Step[],
  drive: Driver,
): Promise<{ steps: number; mismatch: Mismatch | null }> {
  for (const [step, { command, expected }] of trace.entries()) {
    const actual = await drive(command);
    const mismatch: Mismatch | null = JSON.parse(bindings.compareObservations(
      JSON.stringify({ law, expected: [expected], actual: [actual] }, encodeObservation),
    ));
    if (mismatch) return { steps: step, mismatch: { ...mismatch, step } };
  }
  return { steps: trace.length - 1, mismatch: null };
}
