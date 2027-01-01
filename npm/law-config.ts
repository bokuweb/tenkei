import { isDeepStrictEqual } from "node:util";
import { randomInt } from "node:crypto";
import { appendFileSync } from "node:fs";
import { readOracleConfig, type OracleConfigOptions, type OracleRunConfig } from "../ts/config.ts";
import { loadTenkei } from "./node-loader.ts";
import { oracleFixedSeed } from "./route.ts";

const wasm = await loadTenkei();
let options: OracleConfigOptions = {};
let configured: OracleRunConfig | undefined;
let explicit = false;
let defaultsRead = false;
let replayRead = false;

function settings() {
  if (!explicit) defaultsRead = true;
  return options;
}

export type OracleConfigurationOptions = {
  envPrefix?: string;
  registry?: Iterable<string>;
  retiredVariables?: Iterable<string>;
};

type Environment = Readonly<Record<string, string | undefined>>;

function read(environment: Environment, settings: OracleConfigOptions) {
  const prefix = (settings.prefix ?? "ORACLE") + "_";
  // Finding every name lists the whole environment. These lookups tell gap-reads.ts which names count.
  for (const name of [prefix + "*", ...settings.retired ?? []]) void (name in environment);
  const selected = Object.fromEntries(Object.entries(environment)
    .filter(([key]) => key.startsWith(prefix) || settings.retired?.includes(key)));
  const input = { ...settings, oracle_messages: true };
  return readOracleConfig(wasm, selected, input);
}

export function runConfig() {
  const expected = process.env.TENKEI_REPLAY_PREFIX;
  if (expected !== undefined && expected !== prefix()) {
    throw new Error(`Replay prefix mismatch. CLI selected ${expected}, project uses ${prefix()}`);
  }
  replayRead = true;
  return configured ??= read(process.env, settings());
}

export function prefix() {
  return settings().prefix ?? "ORACLE";
}

export function validateOraclePropertyRegistry(ids: readonly string[]): ReadonlySet<string> {
  read({}, { registry: ids });
  return new Set(ids);
}

export function configureOracles(input: OracleConfigurationOptions = {}) {
  const next = {
    prefix: input.envPrefix,
    registry: input.registry && Array.from(input.registry),
    retired: input.retiredVariables && Array.from(input.retiredVariables),
  };
  const config = read(process.env, next);
  if (!explicit && defaultsRead && ((next.prefix ?? "ORACLE") !== "ORACLE" || next.registry || next.retired?.length)) {
    throw new Error("configureOracles must run before reading default settings");
  }
  if (replayRead && configured && (!isDeepStrictEqual(config.selection, configured.selection) ||
      config.calibration !== configured.calibration)) {
    throw new Error("configureOracles would change the replay selection already in use");
  }
  explicit = true;
  options = next;
  configured = config;
}

export function assertRegisteredOracleProperty(id: string) {
  const { registry } = settings();
  if (!id.trim() || (registry && !registry.includes(id))) {
    throw new Error("unknown oracle property: " + id);
  }
}

export type OracleReplayConfig = {
  campaignSeed: number | undefined;
  replayPath: string | undefined;
  replayProperty: string | undefined;
  replayUnit?: string | undefined;
};

const fixed = new WeakSet<Partial<OracleReplayConfig>>();
export function readOracleRunConfig(environment?: Environment): Readonly<OracleReplayConfig & { multiplier: number }> {
  const { selection, multiplier } = environment ? read(environment, settings()) : runConfig();
  const replay = selection.kind === "replay" ? selection : undefined;
  const config = Object.freeze({
    multiplier, campaignSeed: selection.seed ?? undefined, replayPath: replay?.path,
    replayProperty: replay?.property, replayUnit: replay?.unit ?? undefined,
  });
  if (!environment) fixed.add(config);
  return config;
}

export function oracleReplayRequested() {
  return runConfig().selection.kind === "replay";
}

export function oracleReplaySkips(...ids: string[]) {
  ids.forEach(assertRegisteredOracleProperty);
  const { selection } = runConfig();
  return selection.kind === "replay" && !ids.includes(selection.property);
}

export function oracleReplayTest<T extends { skip: unknown }>(test: T, ...ids: string[]): T {
  return oracleReplaySkips(...ids) ? test.skip as T : test;
}

export function oracleCalibrationTest<T extends { skip: unknown }>(test: T, id: string, fault: string): T {
  const skip = oracleReplaySkips(id) || (oracleReplayRequested() && runConfig().calibration !== fault);
  return skip ? test.skip as T : test;
}

export function oracleRuns(base: number) {
  const runs = base * runConfig().multiplier;
  if (!Number.isSafeInteger(runs) || runs <= 0) throw new RangeError("Expected a positive oracle run count");
  return runs;
}

export type OracleReplayWitness = {
  property: string; seed: number; path: string | undefined; numRuns: number; failed: boolean; file?: string;
};

type RunDetails<T = unknown> = {
  counterexample?: T | null;
  seed: number; runConfiguration: { path?: string }; numRuns: number; failed: boolean; errorInstance?: unknown;
};

function record(witness: OracleReplayWitness) {
  let config;
  try {
    config = runConfig();
  } catch {
    return;
  }
  const { selection, witness: file } = config;
  if (file && selection.kind === "replay" && witness.seed === selection.seed &&
      witness.property === selection.property && witness.path === selection.path) {
    try {
      appendFileSync(file, JSON.stringify(witness) + "\n");
    } catch {
      return;
    }
  }
}

export function recordOracleReplay<T>(property: string, result: RunDetails<T>) {
  record({ property, seed: result.seed, path: result.runConfiguration.path, numRuns: result.numRuns, failed: result.failed });
}

export function recordOracleFiniteReplay(property: string, evidence: { seed: number; path: string; failed: boolean; file?: string; numRuns?: number }) {
  record({ property, numRuns: 1, ...evidence });
}

export function oracleReplayReporter(property: string, seed: number, path: string): {
  reporter?: <T>(result: RunDetails<T>) => void;
  asyncReporter?: <T>(result: RunDetails<T>) => Promise<void>;
} {
  const { selection, witness, witness_mode } = runConfig();
  if (!witness || selection.kind !== "replay" || selection.seed !== seed ||
      selection.path !== path || selection.property !== property) return {};
  const reporter = (result: RunDetails) => {
    recordOracleReplay(property, result);
    if (result.failed) throw new Error("Property failed after " + result.numRuns + " tests (seed " + seed + ", path " + path + ")", { cause: result.errorInstance });
  };
  return witness_mode === "sync" ? { reporter } : { asyncReporter: async (result: RunDetails) => reporter(result) };
}

export function withOracleFixedHistories<T extends { numRuns: number; path?: string }, H>(parameters: T, examples: readonly H[]) {
  return { ...parameters, numRuns: parameters.numRuns + (parameters.path === undefined ? examples.length : 0), examples: [...examples] };
}

type Parameters = { numRuns: number; seed: number; path?: string } & ReturnType<typeof oracleReplayReporter>;
type Selection = Partial<OracleReplayConfig> | number | undefined;
export function oracleRandomParameters<T>(numRuns: number, replay: Selection, property: string | undefined, examples: readonly T[]): Parameters & { examples: T[] };
export function oracleRandomParameters(numRuns: number, replay: Selection, property?: string): Parameters;
export function oracleRandomParameters<T>(numRuns: number, replay: Selection, property?: string, examples?: readonly T[]) {
  if (property !== undefined) assertRegisteredOracleProperty(property);
  const config = typeof replay === "number" ? { campaignSeed: replay } : replay;
  const seed = config?.campaignSeed ?? randomInt(-2147483648, 2147483648);
  console.info("ORACLE_SEED " + JSON.stringify({ property: property ?? null, seed }));
  const path = property && config?.replayProperty === property ? config.replayPath : undefined;
  const parameters: Parameters = {
    ...(config && fixed.has(config) && config.campaignSeed !== undefined ? oracleFixedSeed(seed) : { seed }),
    numRuns: path ? 1 : numRuns,
    ...(property && path ? { path, ...oracleReplayReporter(property, seed, path) } : {}),
  };
  return examples ? withOracleFixedHistories(parameters, examples) : parameters;
}

export function oraclePropertyOptions<T>(base: number, property: string | undefined, options: { examples: readonly T[] }): Parameters & { examples: T[] };
export function oraclePropertyOptions(base: number, property?: string): Parameters;
export function oraclePropertyOptions<T>(base: number, property?: string, options?: { examples: readonly T[] }) {
  const parameters = oracleRandomParameters(oracleRuns(base), readOracleRunConfig(), property);
  return options ? withOracleFixedHistories(parameters, options.examples) : parameters;
}
