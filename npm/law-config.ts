import { randomInt } from "node:crypto";
import { appendFileSync } from "node:fs";
import { readOracleConfig, type OracleConfigOptions, type OracleRunConfig } from "../ts/config.ts";
import { loadTenkei } from "./node.ts";
import { oracleFixedSeed } from "./route.ts";

const wasm = await loadTenkei();
let options: OracleConfigOptions = {};
let configured: OracleRunConfig | undefined;

export type OracleConfigurationOptions = {
  envPrefix?: string;
  registry?: Iterable<string>;
  retiredVariables?: Iterable<string>;
};

type Environment = Readonly<Record<string, string | undefined>>;

function read(environment: Environment, settings: OracleConfigOptions) {
  const prefix = (settings.prefix ?? "ORACLE") + "_";
  const selected = Object.fromEntries(Object.entries(environment)
    .filter(([key]) => key.startsWith(prefix) || settings.retired?.includes(key)));
  return readOracleConfig(wasm, selected, settings);
}

export function runConfig() {
  return configured ??= read(process.env, options);
}

export function prefix() {
  return options.prefix ?? "ORACLE";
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
  if (configured && JSON.stringify(config) !== JSON.stringify(configured)) {
    throw new Error("Cannot change an active oracle selection");
  }
  options = next;
  configured = config;
}

export function assertRegisteredOracleProperty(id: string) {
  if (!id.trim() || (options.registry && !options.registry.includes(id))) {
    throw new Error("Unknown oracle property " + JSON.stringify(id));
  }
}

export type OracleReplayConfig = {
  campaignSeed?: number;
  replayPath?: string;
  replayProperty?: string;
  replayUnit?: string;
};

const fixed = new WeakSet<OracleReplayConfig>();
export function readOracleRunConfig(environment?: Environment): Readonly<OracleReplayConfig & { multiplier: number }> {
  const { selection, multiplier } = environment ? read(environment, options) : runConfig();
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
  property: string; seed: number; path?: string; numRuns: number; failed: boolean; file?: string;
};

type RunDetails = {
  seed: number; runConfiguration: { path?: string }; numRuns: number; failed: boolean; errorInstance?: unknown;
};

function record(witness: OracleReplayWitness) {
  const { selection, witness: file } = runConfig();
  if (file && selection.kind === "replay" && witness.seed === selection.seed &&
      witness.property === selection.property && witness.path === selection.path) {
    appendFileSync(file, JSON.stringify(witness) + "\n");
  }
}

export function recordOracleReplay(property: string, result: RunDetails) {
  record({ property, seed: result.seed, path: result.runConfiguration.path, numRuns: result.numRuns, failed: result.failed });
}

export function recordOracleFiniteReplay(property: string, evidence: { seed: number; path: string; failed: boolean; file?: string }) {
  record({ property, numRuns: 1, ...evidence });
}

export function oracleReplayReporter(property: string, seed: number, path: string) {
  const { selection, witness } = runConfig();
  if (!witness || selection.kind !== "replay" || selection.seed !== seed ||
      selection.path !== path || selection.property !== property) return {};
  const reporter = (result: RunDetails) => {
    recordOracleReplay(property, result);
    if (result.failed) throw result.errorInstance ?? new Error("Oracle replay failed");
  };
  return { reporter, asyncReporter: async (result: RunDetails) => reporter(result) };
}

export function withOracleFixedHistories<T extends { numRuns: number; path?: string }, H>(parameters: T, examples: readonly H[]) {
  return { ...parameters, numRuns: parameters.numRuns + (parameters.path === undefined ? examples.length : 0), examples: [...examples] };
}

type Parameters = { numRuns: number; seed: number; path?: string } & ReturnType<typeof oracleReplayReporter>;
type Selection = OracleReplayConfig | number | undefined;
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
