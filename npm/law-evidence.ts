import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { compareExecutions, type Execution } from "../ts/conformance.ts";
import type { Json } from "../ts/index.ts";
import { encodeOracleData } from "../ts/data.ts";
import type { Example, Source } from "./law-histories.ts";
import type { OraclePropertyOptions, Observation } from "./laws.ts";
import { OracleModelError } from "./law-errors.ts";

export const hash = (text: string | Buffer) => createHash("sha256").update(text).digest("hex");
export const projectPath = (file: string) => relative(process.cwd(), file).split(sep).join("/");

export type Regression = {
  version: 1; property: string; file: string; original: unknown; reduced: unknown;
  witness: { law: string; checkpoint: string; difference: string };
};

export function hasSharedReferenceOrAccessor(input: unknown): boolean {
  const seen = new Set<object>();
  const pending = [input];
  while (pending.length) {
    const value = pending.pop();
    if (value === null || typeof value !== "object") continue;
    if (seen.has(value)) return true;
    seen.add(value);
    for (const key of Object.keys(value)) {
      const property = Object.getOwnPropertyDescriptor(value, key);
      if (!property || !("value" in property)) return true;
      pending.push(property.value);
    }
  }
  return false;
}

export function saveCase(directory: string, item: Regression) {
  if (hasSharedReferenceOrAccessor(item.original) || hasSharedReferenceOrAccessor(item.reduced)) return;
  const json = JSON.stringify(item, null, 2) + "\n";
  if (!isDeepStrictEqual(item, JSON.parse(json))) throw new Error("Regression inputs must round-trip through JSON");
  mkdirSync(directory, { recursive: true });
  const file = join(directory, hash(JSON.stringify([item.property, item.file, item.reduced, item.witness])) + ".json");
  try {
    writeFileSync(file, json, { flag: "wx", mode: 0o600 });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    const old = JSON.parse(readFileSync(file, "utf8"));
    if (!isDeepStrictEqual({ ...old, original: item.original }, item)) throw new Error("Conflicting regression " + file);
  }
  return file;
}

export function logEvidence(record: object) {
  const path = process.env.TENKEI_VERIFICATION;
  if (path) appendFileSync(path, JSON.stringify(record) + "\n");
}

type Sample = { observations: readonly Observation[]; reached: Set<string>; plan: unknown; expected: unknown; failure?: unknown };

export function checkRepeat(id: string, example: Example<unknown>, first: Sample, second?: Sample) {
  const where = id + " " + (example.unit ?? "enumerated") + " path " + example.path;
  for (const field of ["plan", "observations", "expected", "reached", "failure"] as const) {
    if (second && isDeepStrictEqual(first[field], second[field])) continue;
    let step = "";
    if (second && field === "observations") {
      const index = first.observations.findIndex((item, i) => !isDeepStrictEqual(item, second.observations[i]));
      step = " step " + (index < 0 ? first.observations.length : index);
    }
    logEvidence({ kind: "nondeterministic", id, field, path: example.path, unit: example.unit, step });
    throw new OracleModelError(where + " was nondeterministic in " + field + step);
  }
}

const digest = (input: unknown) => hash(JSON.stringify(encodeOracleData(input)));

export function visit(example: Example<unknown>, result: Sample) {
  return {
    unit: example.unit, path: example.path, seed: example.seed, input: digest(example.history),
    plan: digest(result.plan), model: digest(result.expected), reached: digest([...result.reached].sort()),
    observations: result.observations.map(item => digest(item)),
  };
}

export function lawEvidence<H, E, P>(options: OraclePropertyOptions<H, E, P>, source: Source<H>, path: string, wasm: Parameters<typeof compareExecutions>[0]) {
  const { id, law, owns = [], calibrations = [], work } = options;
  const file = projectPath(path);
  const checkpoints = new Set<string>();
  const fixed = "fixed" in source ? source.fixed ?? [] : [];
  const strict = process.env.TENKEI_STRICT === "1";
  let count = 0;
  const visits: object[] = [];
  const executions: Execution[] = [];
  function conformance() {
    if (!executions.length) return;
    const report = compareExecutions(wasm, id, executions);
    logEvidence({ kind: "conformance", file, report });
    return report;
  }
  return {
    conformance,
    recordQuint(example: Example<H>, result: Sample) {
      if (!options.quintSteps) return;
      const steps = options.quintSteps(example.history);
      const trace = result.observations.filter(item => item.checkpoint !== "reach");
      const observations: Json[] = [];
      for (const [index, item] of trace.entries()) {
        if (index >= steps.length || item.checkpoint !== String(index) || item.value === undefined) {
          if (result.failure) break;
          throw new OracleModelError("Invalid Quint checkpoint for " + id + " at step " + index);
        }
        observations.push(item.value as Json);
      }
      executions.push({ steps, observations });
    },
    observe(example: Example<H>, result: Sample) {
      count++;
      for (const item of result.observations) checkpoints.add(item.checkpoint);
      if (strict) visits.push(visit(example, result));
    },
    finish() {
      const replay = conformance();
      if (replay?.divergences.length) throw new OracleModelError("Quint mismatch for " + id);
      const contract = {
        id, file, statement: law.statement, authority: law.authority, invariants: law.invariants,
        modelCheck: law.modelCheck, limits: law.limits, owns: [...owns].sort(),
        ...(law.authority.endsWith(".qnt") && { specification: hash(readFileSync(law.authority)) }),
        histories: "enumerated" in source ? source.enumerated.length : { runs: source.runs },
        ...("arbitrary" in source && {
          fixedSeeds: source.fixedSeeds ?? [], fixed: fixed.map(item => ({ name: item.name, digest: digest(item.history), enters: item.enters })),
          constructed: source.constructed?.map(({ name, enters, drawnBases }) =>
            ({ name, enters, drawnBases: drawnBases ?? source.drawnBases ?? 0 })) ?? [],
          bases: source.bases ?? 5,
        }),
        states: source.states ?? [], measured: source.measured ?? [], workRatio: work?.ratio,
        checkpoints: [...checkpoints].sort(),
        ...(replay && { conformance: {
          states: replay.states.total, transitions: replay.transitions.total,
          distinctHistories: replay.historyIds.length, historyIds: replay.historyIds,
          stateIds: replay.states.ids, transitionIds: replay.transitions.ids,
        } }),
        calibrations: calibrations.map(({ name, law, history, difference }) =>
          ({ name, law, history, difference: difference instanceof RegExp ? String(difference) : difference })),
      };
      logEvidence({ kind: "completed", contract, count, visits });
    },
  };
}
