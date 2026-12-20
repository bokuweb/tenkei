import { existsSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { runConfig } from "./law-config.ts";
import fc from "fast-check";
import { test } from "vitest";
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
        const title = name ? id + " " + name : id;
        test(title, () => run({
          select,
          command: variables => replayLine(file, id, name, variables),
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
      if (selection.kind === "replay") {
        const valid = "arbitrary" in source
          ? selection.unit === "random seed: generated" || source.constructed?.some(h => selection.unit === "random seed: " + h.name)
          : selection.unit === null;
        if (!valid) throw new Error(id + ": invalid replay unit " + selection.unit);
      }
      const shared = options.calibrations?.length || options.probeHistories || process.env.TENKEI_VERIFICATION ||
        process.env.TENKEI_REGRESSION || states.length;
      if ("arbitrary" in source) {
        if (shared || source.fixed?.length || source.constructed?.length) return unit();
        if (selection.kind !== "replay") {
          for (const seed of source.fixedSeeds ?? []) unit("fixed seed " + seed + ": generated", { kind: "fixed", seed });
        }
        unit("random seed: generated", { kind: "random" });
      } else {
        const cases = "enumerated" in source ? source.enumerated : source;
        const labels = cases.map((value, index) => {
          const label = options.label?.(value) ?? "case " + index;
          if (label === "reach" || label === "determinism") throw new Error(id + ': label "' + label + '" names a framework test');
          return label;
        });
        if (shared || !cases.length || selection.kind === "replay") return unit();
        if (labels.includes("") || new Set(labels).size !== labels.length) throw new Error(id + ": empty or duplicate case label");
        labels.forEach((label, index) => unit(label, { kind: "case", index }));
      }
      if (selection.kind !== "replay") unit("determinism", { kind: "determinism" });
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
