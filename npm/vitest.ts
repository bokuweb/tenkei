import { existsSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { prefix, runConfig, oraclePropertyOptions, oracleRandomParameters, oracleRuns } from "./law-config.ts";
import fc from "fast-check";
import { describe, test } from "vitest";
import {
  fastCheckCampaign, oracleProperty as register,
  type EnumeratedHistories, type GeneratedHistories as Campaign, type OraclePropertyOptions as Options,
} from "./oracles.ts";

export * from "./oracles.ts";

export interface GeneratedHistories<H> extends Omit<Campaign<H>, "arbitrary"> {
  arbitrary: fc.Arbitrary<H>;
}
export type OraclePropertyOptions<H, E, P = H> = Omit<Options<H, E, P>, "histories"> & {
  histories: readonly H[] | EnumeratedHistories<H> | GeneratedHistories<H>;
};

export function oracleProperty<const H, E, P = H>(options: OraclePropertyOptions<H, E, P>) {
  const { histories } = options;
  const source = "arbitrary" in histories ? {
    ...histories,
    arbitrary: fastCheckCampaign(params => fc.sample(histories.arbitrary, params), histories.arbitrary),
  } : histories;
  register({ ...options, histories: source }, {
    register(file, timeout, run) {
      const { id } = options;
      function unit(name?: string, select?: Parameters<typeof run>[0]["select"]) {
        const title = name ?? id;
        const skipped = selection.kind === "replay" &&
          (selection.property !== id || (name !== undefined && name !== selection.unit));
        test.skipIf(skipped)(title, () => run({
          select,
          campaignSeed,
          command: variables => replayLine(file, id, variables && select?.kind === "fixed" ? "random seed: " + select.name : name, variables),
        }), timeout);
      }
      const selection = runConfig().selection;
      const states = [...("states" in source ? source.states ?? [] : []),
        ...("measured" in source ? source.measured ?? [] : [])];
      const probes = states.some(state => typeof state !== "string");
      if ("enumerated" in source) {
        const extra = Object.keys(source).find(key => !["enumerated", "states", "measured"].includes(key));
        if (extra) throw new Error(id + ": an enumerated source takes `enumerated`, `states`, and `measured`; `" + extra + "` is invalid");
        if (probes) throw new Error(id + ": an enumerated source declares its states by name");
      }
      if (probes !== Boolean(options.predict)) throw new Error(id + ": pair probe-bound states with predict");
      for (const { name, difference } of options.calibrations ?? []) {
        if (difference === "" || (difference instanceof RegExp && new RegExp(difference).test(""))) {
          throw new Error(id + ': calibration "' + name + '" requires difference to exclude the empty string');
        }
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
      const shared = options.calibrations?.length || options.probeHistories || process.env.TENKEI_VERIFICATION ||
        process.env.TENKEI_REGRESSION || probes;
      if ("arbitrary" in source) {
        if (shared || source.drawnBases || source.constructed?.some(c => c.drawnBases)) return unit();
        const names = [...(source.constructed ?? []).map(c => c.name), "generated"];
        describe(id, () => {
          for (const seed of source.fixedSeeds ?? []) {
            for (const name of names) unit("fixed seed " + seed + ": " + name, { kind: "fixed", seed, name });
          }
          for (const name of names) unit("random seed: " + name, { kind: "random", name });
          for (const { name } of source.fixed ?? []) {
            unit("fixed history: " + name, { kind: "history", name });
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
          const label = options.label?.(value) ?? "case " + index;
          if (label === "reach" || label === "determinism") throw new Error(id + ': label "' + label + '" names a framework test');
          return label;
        });
        if (shared || states.length || !cases.length || selection.kind === "replay") return unit();
        if (labels.includes("") || new Set(labels).size !== labels.length) throw new Error(id + ": empty or duplicate case label");
        describe(id, () => {
          labels.forEach((label, index) => unit(label, { kind: "case", index }));
          unit("determinism", { kind: "determinism" });
        });
      }
    },
  });
}

function replayLine(file: string, id: string, name: string | undefined, variables?: Record<string, string>) {
  let root = dirname(file);
  while (!existsSync(join(root, ".git")) && dirname(root) !== root) root = dirname(root);
  const path = relative(dirname(root) === root ? process.cwd() : root, file);
  const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const windows = process.platform === "win32";
  const quote = (s: string) => windows ? "'" + s.replaceAll("'", "''") + "'" : "'" + s.replaceAll("'", "'\\''") + "'";
  const pattern = "^" + escape(id) + (name ? "(?: | > )" + escape(name) : "") + "$";
  const agent = process.env.npm_config_user_agent ?? "";
  const runner = agent.startsWith("pnpm/") ? "pnpm exec" : agent.startsWith("yarn/") ? "yarn run" : windows ? "npx --no '--'" : "npx --no --";
  const command = runner + " oracle-replay " + quote(path.startsWith("-") ? "./" + path : path) + " -t " + quote(pattern);
  const action = variables ? "Replay" : "Rerun";
  const assignments = Object.entries(variables ?? {}).map(([key, value]) =>
    windows ? "$env:" + key + "=" + quote(value) + "; " : key + "=" + quote(value) + " ");
  return action + (windows ? " (PowerShell): " : ": ") + assignments.join("") + command;
}
