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

export type Driver = (command: Json) => Json | Promise<Json>;

export async function replay(
  bindings: OracleBindings,
  law: string,
  source: string,
  drive: Driver,
): Promise<{ steps: number; mismatch: Mismatch | null }> {
  const trace: Step[] = JSON.parse(bindings.parseTrace(source));
  const actual: Json[] = [];
  for (const { command } of trace) {
    actual.push(await drive(command));
  }
  const mismatch: Mismatch | null = JSON.parse(bindings.compareObservations(
    JSON.stringify({ law, expected: trace.map(({ expected }) => expected), actual }),
  ));
  return { steps: trace.length - 1, mismatch };
}
