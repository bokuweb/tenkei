import type { CalibrationHistory } from "./law-histories.ts";
import { enumeratedHistoryName } from "../ts/data.ts";
import { existsSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { prefix, runConfig, oraclePropertyOptions, oracleRandomParameters, oracleRuns } from "./law-config.ts";
import fc, { type RunDetails } from "fast-check";
import * as replay from "./law-config.ts";
import { describe, expect, test } from "vitest";
import {
  fastCheckCampaign, oracleProperty as register,
  type OracleReplayConfig, type Verdict,
  type EnumeratedHistories, type GeneratedHistories as Campaign, type OraclePropertyOptions as Options,
} from "./oracles.ts";

export * from "./oracles.ts";

// The standalone runner accepts minimal replay records. Vitest consumers use
// fast-check's full discriminated union, including in reporter callbacks.
export const recordOracleReplay: <T>(property: string, details: RunDetails<T>) => void = replay.recordOracleReplay;
export const oracleReplayReporter: (property: string, seed: number, path: string) => {
  reporter?: <T>(details: RunDetails<T>) => void;
  asyncReporter?: <T>(details: RunDetails<T>) => Promise<void>;
} = replay.oracleReplayReporter;
export { useOracleClock } from "./vitest-clock.ts";

interface CampaignInput<H> extends Omit<Campaign<H>, "arbitrary"> {
  arbitrary: fc.Arbitrary<H>;
}
export interface GeneratedHistories<H> extends CampaignInput<H> {
  fixedSeeds: readonly number[];
}
type PropertyInput<H, E, P> = Omit<Options<H, E, P>, "histories"> & {
  histories: readonly H[] | EnumeratedHistories<H> | CampaignInput<H>;
};
export type OraclePropertyOptions<H, E, P = H> = Omit<Options<H, E, P>, "histories"> & {
  histories: readonly H[] | EnumeratedHistories<H> | GeneratedHistories<H>;
};

type PortableParameters = {
  numRuns: number;
  seed?: number;
  path?: string;
} & ReturnType<typeof oracleReplayReporter>;

/** Use as a parameter type for suites shared with @tanstack/oracles.
 * Direct imports retain Tenkei's more precise verdicts and clock controls.
 */
export type PortableOracleApi = Pick<typeof import("./oracles.ts"),
  | "OracleCheckpointFailure" | "OracleDataError" | "OracleFailureReport" | "OracleModelError" | "OracleViolation"
  | "assertRegisteredOracleProperty" | "atOracleCheckpoint" | "configureOracles" | "createOracleFailureFidelity"
  | "forwardCut" | "oracleCalibrationTest" | "oracleReplayRequested" | "oracleReplaySkips" | "oracleReplayTest"
  | "oracleRoute" | "oracleRouteOf" | "oracleRuns" | "readOracleRunConfig" | "recordOracleFiniteReplay"
  | "scheduleFrom" | "validateOraclePropertyRegistry" | "withOracleFixedHistories"
> & {
  recordOracleReplay: typeof recordOracleReplay;
  oracleReplayReporter: typeof oracleReplayReporter;
  pass: Verdict;
  violation: (...args: Parameters<typeof import("./oracles.ts").violation>) => Verdict;
  differs: (...args: Parameters<typeof import("./oracles.ts").differs>) => Verdict | undefined;
  withinTurns: (promise: Promise<unknown>, turns: number) => Promise<boolean>;
  useOracleClock: (options?: { maxTimers?: number }) => { release: () => void };
  oracleProperty: <const H, E, P = H>(options: Omit<OraclePropertyOptions<H, E, P>, "observeUntil" | "owns"> & { owns: readonly string[] }) => void;
  // Each package uses a private symbol for the route marker.
  oracleFixedSeed: <T extends object = object>(seed: number, parameters?: T) => T & { seed: number };
  oracleRandomParameters: {
    <T>(runs: number, replay: OracleReplayConfig | number | undefined, property: string | undefined,
      examples: readonly T[]): PortableParameters & { examples: T[] };
    (runs: number, replay: OracleReplayConfig | number | undefined, property?: string): PortableParameters;
  };
  oraclePropertyOptions: {
    <T>(runs: number, property: string | undefined, options: { examples: readonly T[] }): PortableParameters & { examples: T[] };
    (runs: number, property?: string): PortableParameters;
  };
};

const warned = new Set<string>();

export function oracleProperty<const H, E, P = H>(options: PropertyInput<H, E, P>) {
  const { histories } = options;
  const source = "arbitrary" in histories ? {
    ...histories,
    arbitrary: fastCheckCampaign(params => fc.sample(histories.arbitrary, params), histories.arbitrary),
  } : histories;
  // The upstream JavaScript gap fixtures omit limits. Keep the TypeScript
  // contract and reject explicit blank limits, but identify missing metadata.
  const law = options.law.limits === undefined
    ? { ...options.law, limits: "Not specified" }
    : options.law;
  const campaign = { ...options, law, histories: source };
  register(campaign, {
    file: expect.getState().testPath,
    register(file, timeout, run) {
      const { id } = options;
      const entries = new Map<number, ReadonlySet<string>>();
      function resolveSelector(name: string, history: CalibrationHistory, labels?: readonly string[]): CalibrationHistory {
        const invalid = () => new Error(id + ': calibration history selector for "' + name + '" must identify exactly one history');
        if (!history || typeof history !== "object" || Array.isArray(history) || Object.keys(history).length !== 1) throw invalid();
        const key = Object.keys(history)[0];
        if (key === "enumerated" && "enumerated" in history && labels) {
          const target = history.enumerated;
          const at = typeof target === "string" ? labels.indexOf(target) : target;
          if (!Number.isInteger(at) || at < 0 || at >= labels.length ||
              (typeof target === "string" && labels.lastIndexOf(target) !== at)) throw invalid();
          return { enumerated: at };
        }
        if (!("arbitrary" in source)) throw invalid();
        if (key === "constructed" && "constructed" in history && source.constructed?.some(c => c.name === history.constructed)) {
          return { constructed: history.constructed };
        }
        if (key === "fixed" && "fixed" in history && source.fixed?.some(c => c.name === history.fixed)) {
          return { fixed: history.fixed };
        }
        throw invalid();
      }
      function resolveCalibrations(labels?: readonly string[]) {
        campaign.calibrations = options.calibrations?.map(c => c.history === undefined ? c :
          { ...c, history: resolveSelector(c.name, c.history, labels) });
      }
      function calibrations(labels?: readonly string[]) {
        campaign.calibrations?.forEach(({ name, history }, index) => {
          const label = history && "enumerated" in history ? labels?.[Number(history.enumerated)] : undefined;
          unit("calibration: " + name, { kind: "calibration", index, history, label });
        });
        for (const control of forced) {
          unit("calibration: " + control.name, { kind: "calibration", forced: control, history: control.history });
        }
      }
      function unit(name?: string, select?: Parameters<typeof run>[0]["select"]) {
        const title = name ?? id;
        const skipped = selection.kind === "replay" &&
          (selection.property !== id || (name !== undefined && name !== selection.unit));
        test.skipIf(skipped)(title, ({ signal, task }) => {
          Object.assign(task.meta, { tenkeiOracle: true });
          return run({
            select, signal, stringify: fc.stringify,
            // Leave the second half of a timed unit for its last candidate and failure report.
            shrinkUntil: timeout > 0 ? performance.now() + timeout / 2 : Infinity,
            campaignSeed,
            command: variables => replayLine(file, id, task.suite, variables && select?.kind === "fixed" ? "random seed: " + select.name : name, variables),
          });
        }, timeout);
      }
      const selection = runConfig().selection;
      const states = [...("states" in source ? source.states ?? [] : []),
        ...("measured" in source ? source.measured ?? [] : [])];
      const probes = states.filter(state => typeof state !== "string");
      if ("enumerated" in source) {
        const extra = Object.keys(source).find(key => !["enumerated", "states", "measured"].includes(key));
        if (extra) throw new Error(id + ": an enumerated source takes `enumerated`, `states`, and `measured`; `" + extra + "` is invalid");
        if (probes.length) throw new Error(id + ": an enumerated source declares its states by name");
      }
      if (Boolean(probes.length) !== Boolean(options.predict)) throw new Error(id + ": pair probe-bound states with predict");
      const bindings = new Map(Object.entries(options.probeHistories ?? {}));
      const bindingError = (name: string, reason: string) =>
        new Error(id + ': calibration history selector for probe state "' + name + '": ' + reason);
      for (const [name, binding] of bindings) {
        if (!probes.some(state => state.name === name)) {
          throw bindingError(name, "the state is not probe-bound");
        }
        if (!binding || typeof binding !== "object" || Array.isArray(binding) || binding.notEntered === undefined) {
          throw bindingError(name, "supply a binding with notEntered");
        }
        if (binding.entered === undefined && "arbitrary" in source) {
          const entering = source.constructed?.filter(c => c.enters.includes(name));
          if (entering?.length !== 1) throw bindingError(name, "select entered explicitly when there is no unique construction");
          bindings.set(name, { ...binding, entered: { constructed: entering[0].name } });
        }
      }
      const calibrationNames = new Set<string>();
      for (const { name, difference } of options.calibrations ?? []) {
        if (!name.trim() || calibrationNames.has(name)) throw new Error(id + ": empty or duplicate calibration name " + name);
        calibrationNames.add(name);
        if (difference === "" || (difference instanceof RegExp && new RegExp(difference).test(""))) {
          throw new Error(id + ': calibration "' + name + '" requires difference to exclude the empty string');
        }
      }
      // Requirements take precedence over resolving an explicit history.
      const forced = probes.flatMap(({ name: state, probe }) => {
        const binding = bindings.get(state);
        return [true, false].map(entered => {
          const name = 'probe ' + probe + ' forced ' + (entered ? 'entered' : 'not entered') + ' (state "' + state + '")';
          const history = entered ? binding?.notEntered : binding?.entered;
          return { name, state, probe, entered, history: history === undefined ? undefined : resolveSelector(name, history) };
        });
      });
      const unbound = [...options.calibrations ?? [], ...forced].filter(c => c.history === undefined);
      if (unbound.length && process.env.ORACLE_MANIFEST === undefined && !warned.has(id)) {
        warned.add(id);
        const list = unbound.map(c => '"' + c.name + '"').join(", ");
        console.warn(id + ": calibrations " + list + " have no history binding; using transitional candidate search.");
      }
      if (selection.kind === "replay" && selection.property === id) {
        const valid = "arbitrary" in source
          ? selection.unit === "random seed: generated" || source.constructed?.some(h => selection.unit === "random seed: " + h.name)
          : selection.unit === null;
        if (!valid) throw new Error(selection.unit === null
          ? id + ": " + prefix() + "_PATH of a generated source requires " + prefix() + "_UNIT"
          : id + ": " + prefix() + '_UNIT names "' + selection.unit + '"');
      }
      let seed: number | undefined;
      const campaignSeed = (runs: number) => seed ??= selection.seed === null
        ? oracleRandomParameters(oracleRuns(runs), Math.floor(Math.random() * 2 ** 32) - 2 ** 31, id).seed
        : oraclePropertyOptions(runs, id).seed;
      const shared = process.env.TENKEI_VERIFICATION || process.env.TENKEI_REGRESSION;
      if ("arbitrary" in source) {
        resolveCalibrations();
        if (shared) return unit();
        const names = [...(source.constructed ?? []).map(c => c.name), "generated"];
        describe(id, () => {
          for (const seed of source.fixedSeeds ?? []) {
            for (const name of names) unit("fixed seed " + seed + ": " + name, { kind: "fixed", seed, name });
          }
          for (const name of names) unit("random seed: " + name, { kind: "random", name });
          for (const { name } of source.fixed ?? []) {
            unit("fixed history: " + name, { kind: "history", name });
          }
          calibrations();
          for (const { name } of source.fixed ?? []) {
            unit("determinism: fixed history: " + name, { kind: "determinism", fixed: name });
          }
          for (const c of source.constructed ?? []) {
            unit("determinism: constructed history: " + c.name, { kind: "determinism", name: c.name, index: 0 });
          }
          for (let index = 0; index < 3; index++) {
            unit("determinism: generated " + index, { kind: "determinism", name: "generated", index });
          }
        });
      } else {
        const cases = "enumerated" in source ? source.enumerated : source;
        const labels = cases.map((value, index) => {
          const fallback = enumeratedHistoryName(value, index, !!options.label);
          const label = options.label?.(value) ?? fallback;
          if (label === "reach" || label === "determinism") throw new Error(id + ': label "' + label + '" names a framework test');
          return label;
        });
        resolveCalibrations(labels);
        if (shared || !cases.length || (selection.kind === "replay" && selection.property === id)) return unit();
        if (labels.includes("") || new Set(labels).size !== labels.length) throw new Error(id + ": empty or duplicate case label");
        describe(id, () => {
          labels.forEach((label, index) => unit(label, { kind: "case", index, entries }));
          if ("enumerated" in source && (source.states || source.measured)) unit("reach", { kind: "reach", entries });
          calibrations(labels);
          unit("determinism", { kind: "determinism" });
        });
      }
    },
  });
}

type Suite = { name: string; suite?: Suite };
function replayLine(file: string, id: string, suite: Suite | undefined, name: string | undefined, variables?: Record<string, string>) {
  let root = dirname(file);
  while (!existsSync(join(root, ".git")) && dirname(root) !== root) root = dirname(root);
  const path = relative(dirname(root) === root ? process.cwd() : root, file);
  const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const windows = process.platform === "win32";
  const quote = (s: string) => windows ? "'" + s.replaceAll("'", "''") + "'" : "'" + s.replaceAll("'", "'\\''") + "'";
  const names = name ? [name] : [id];
  for (let at = suite; at; at = at.suite) names.unshift(at.name);
  const pattern = "^" + names.map(escape).join("(?: | > )") + "$";
  const agent = process.env.npm_config_user_agent ?? "";
  const runner = agent.startsWith("pnpm/") ? "pnpm exec" : agent.startsWith("yarn/") ? "yarn run" : windows ? "npx --no '--'" : "npx --no --";
  const command = runner + " oracle-replay " + quote(path.startsWith("-") ? "./" + path : path) + " -t " + quote(pattern);
  const action = variables ? "Replay" : "Rerun";
  const assignments = Object.entries(variables ?? {}).map(([key, value]) =>
    windows ? "$env:" + key + "=" + quote(value) + "; " : key + "=" + (/^-?\d+$/.test(value) ? value : quote(value)) + " ");
  return action + (windows ? " (PowerShell): " : ": ") + assignments.join("") + command;
}
