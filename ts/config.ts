export type OracleConfigOptions = {
  prefix?: string;
  registry?: readonly string[];
  retired?: readonly string[];
};

export type OracleSelection =
  | { kind: "broad"; seed: number | null }
  | { kind: "replay"; seed: number; path: string; property: string; unit: string | null };

export type OracleRunConfig = {
  selection: OracleSelection;
  multiplier: number;
  calibration: string | null;
  witness: string | null;
  witness_mode: string | null;
};

export type OracleConfigBindings = {
  readOracleConfig(source: string): string;
};

/** Validate a host-provided environment with the same rules as Rust. */
export function readOracleConfig(
  bindings: OracleConfigBindings,
  environment: Readonly<Record<string, string | undefined>>,
  options: OracleConfigOptions = {},
): OracleRunConfig {
  return JSON.parse(bindings.readOracleConfig(JSON.stringify({ ...options, environment })));
}
