import { execFile } from "node:child_process";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { isAbsolute, join, relative, resolve, sep } from "node:path";
import { tmpdir } from "node:os";
import { isDeepStrictEqual, promisify } from "node:util";

import type { Checkpoint, Model } from "./campaign.ts";
import type { Json, OracleBindings, Step } from "./index.ts";

type Spec = {
  spec: string;
  main?: string;
  seed?: string;
  executable?: string;
  timeoutMs?: number;
};

export type QuintHistorySource = Spec & (
  | { test: string; samples?: number }
  | {
      init?: string;
      step?: string;
      invariant?: string;
      samples: number;
      maxSteps: number;
      count: number;
    }
);

const exec = promisify(execFile);

function positive(value: number, name: string): string {
  if (!Number.isSafeInteger(value) || value < 1) {
    throw new Error(`${name} must be a positive safe integer`);
  }
  return String(value);
}

function literalMatch(value: string): string {
  if (!value) throw new Error("test must be nonempty");
  return `^${value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`;
}

export async function generateQuintTraces(input: QuintHistorySource): Promise<string[]> {
  const output = await mkdtemp(join(tmpdir(), "tenkei-quint-"));
  try {
    const args = [
      "test" in input ? "test" : "run",
      input.spec,
      `--seed=${input.seed ?? "1"}`,
      `--out-itf=${join(output, "test" in input ? "history.itf.json" : "history{seq}.itf.json")}`,
    ];
    if (input.main !== undefined) args.push(`--main=${input.main}`);

    if ("test" in input) {
      args.push(`--match=${literalMatch(input.test)}`);
      if (input.samples !== undefined) args.push(`--max-samples=${positive(input.samples, "samples")}`);
    } else {
      if (input.count > input.samples) throw new Error("count cannot exceed samples");
      args.push("--mbt", "--verbosity=1",
        `--max-samples=${positive(input.samples, "samples")}`,
        `--max-steps=${positive(input.maxSteps, "maxSteps")}`,
        `--n-traces=${positive(input.count, "count")}`);
      if (input.init !== undefined) args.push(`--init=${input.init}`);
      if (input.step !== undefined) args.push(`--step=${input.step}`);
      if (input.invariant !== undefined) args.push(`--invariant=${input.invariant}`);
    }

    try {
      await exec(input.executable ?? "quint", args, {
        timeout: input.timeoutMs === undefined ? undefined : Number(positive(input.timeoutMs, "timeoutMs")),
      });
    } catch (error) {
      if (error instanceof Error && "stdout" in error && typeof error.stdout === "string" && error.stdout.trim()) {
        throw new Error(`${error.message.trim()}\n${error.stdout.trim()}`, { cause: error });
      }
      throw error;
    }
    const files = (await readdir(output)).filter((name) => /^history\d*\.itf\.json$/.test(name));
    if (files.length === 0) throw new Error("Quint emitted no traces");
    files.sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
    return await Promise.all(files.map((name) => readFile(join(output, name), "utf8")));
  } finally {
    await rm(output, { recursive: true, force: true });
  }
}

export type QuintVerificationSource = {
  spec: string;
  invariant: string;
  maxSteps: number;
  main?: string;
  init?: string;
  step?: string;
  timeoutMs?: number;
  /** Path or command name of the native Tenkei executable. */
  tenkei?: string;
};

export type QuintVerification =
  | { status: "verified" }
  | { status: "violated"; counterexample: { [key: string]: Json } | null };

/** Run the native Quint verifier. Its result is independent of the application replay. */
export async function verifyQuint(input: QuintVerificationSource): Promise<QuintVerification> {
  if (!Number.isSafeInteger(input.maxSteps) || input.maxSteps < 0) {
    throw new RangeError("maxSteps must be a nonnegative safe integer");
  }
  const args = [
    "verify", resolve(input.spec),
    "--invariant", input.invariant, "--max-steps", String(input.maxSteps),
  ];
  for (const [flag, value] of [["--main", input.main], ["--init", input.init], ["--step", input.step]] as const) {
    if (value !== undefined) args.push(flag, value);
  }
  if (input.timeoutMs !== undefined) args.push("--timeout-ms", positive(input.timeoutMs, "timeoutMs"));

  let stdout: string;
  let status: "verified" | "violated";
  try {
    ({ stdout } = await exec(input.tenkei ?? "tenkei", args, { maxBuffer: Infinity }));
    status = "verified";
  } catch (error) {
    if (!(error instanceof Error && "code" in error && error.code === 1
        && "stdout" in error && typeof error.stdout === "string")) throw error;
    stdout = error.stdout;
    status = "violated";
  }
  const result: unknown = JSON.parse(stdout);
  if (result !== null && typeof result === "object" && "status" in result && result.status === status) {
    if (status === "verified") return { status };
    if ("counterexample" in result &&
        (result.counterexample === null ||
          (typeof result.counterexample === "object" && !Array.isArray(result.counterexample)))) {
      return { status, counterexample: result.counterexample as { [key: string]: Json } | null };
    }
  }
  throw new Error(`Unexpected Tenkei verification output for ${status}`);
}

type QuintReplay = {
  module: string;
  /** Trusted action expressions, including the initial action. Return null for unsupported histories. */
  actions(commands: readonly Json[]): readonly string[] | null;
  checkpoints?(steps: readonly Step[]): readonly Checkpoint[];
  executable?: string;
  timeoutMs?: number;
} & ({ spec: string } | { source: string });

function quintImport(directory: string, specPath: string) {
  if (!specPath.endsWith(".qnt")) throw Error("Expected a .qnt specification file");
  const path = relative(directory, specPath.slice(0, -4));
  if (isAbsolute(path) || /["\r\n]/.test(path)) {
    throw new Error("Quint replay cannot represent this relative specification path");
  }
  return ` from "${path.split(sep).join("/")}"`;
}

const replayModule = "TenkeiCommandReplay";
const replayTest = "replayCandidateTest";

/** Compute the plan for each history by evaluating its exact actions in Quint. */
export function createQuintModel(bindings: Pick<OracleBindings, "parseTrace">, options: QuintReplay): Model {
  if (!/^[a-zA-Z_][a-zA-Z_0-9]*$/.test(options.module) || options.module === replayModule) {
    throw new Error("Expected a distinct Quint module name");
  }
  const specPath = "spec" in options ? resolve(options.spec) : null;
  if (specPath !== null && !specPath.endsWith(".qnt")) {
    throw new Error("Expected a .qnt specification file");
  }
  const base = "source" in options ? options.source : "";
  return async (commands) => {
    const actions = options.actions(commands);
    if (actions === null) return null;
    if (actions.length === 0 || actions.length !== commands.length || actions.some((action) => !action.trim())) {
      throw new Error("Quint replay needs one action per command, including the initial action");
    }
    const [initial, ...subsequent] = actions;
    const directory = await mkdtemp(join(tmpdir(), "tenkei-quint-"));
    try {
      const spec = join(directory, "candidate.qnt");
      const imported = specPath === null ? "" : quintImport(directory, specPath);
      const continuations = subsequent.map((action) => `    .then(${action})`);
      const replay = [
        base, `module ${replayModule} {`, `  import ${options.module}.*${imported}`,
        `  run ${replayTest} = (${initial})`, ...continuations, "}", "",
      ].join("\n");
      await writeFile(spec, replay);
      const [trace, ...duplicates] = await generateQuintTraces({
        spec, main: replayModule, test: replayTest, samples: 1,
        executable: options.executable, timeoutMs: options.timeoutMs,
      });
      if (!trace || duplicates.length !== 0) throw new Error("Expected one Quint candidate trace");
      const steps: Step[] = JSON.parse(bindings.parseTrace(trace));
      if (!isDeepStrictEqual(steps.map(({ command }) => command), commands)) {
        throw new Error("Quint replay returned different commands");
      }
      return options.checkpoints?.(steps) ??
        steps.map(({ expected }, step) => ({ step, expected, name: `step.${step}` }));
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  };
}

export type QuintActionSource = Spec & {
  main: string;
  init?: string;
  actions: string[];
  maxSteps: number;
  limit?: number;
};

export async function generateQuintActionTraces(
  wasm: { actionPaths(actions: number, depth: number, limit: number): string },
  input: QuintActionSource,
): Promise<string[]> {
  const { actions, maxSteps, limit = 256, init = "init", main } = input;
  if (![main, init, ...actions].every(name => typeof name === "string" && /^[A-Za-z_][A-Za-z0-9_]*$/.test(name))
      || main === "TenkeiPaths" || new Set(actions).size !== actions.length) {
    throw Error("Expected Quint identifiers and distinct action names");
  }
  if (!Number.isSafeInteger(maxSteps) || maxSteps < 1 || maxSteps > 64 ||
      !Number.isSafeInteger(limit) || limit < 1 || limit > 4096) throw Error("Invalid action depth or history limit");
  const paths: number[][] = JSON.parse(wasm.actionPaths(actions.length, maxSteps, limit));
  const directory = await mkdtemp(join(tmpdir(), "tenkei-paths-"));
  try {
    const suite = join(directory, "paths.qnt");
    const runs = paths.map((path, i) =>
      "  run tenkei" + i + "Test = " + init + path.map(index => ".then(" + actions[index] + ")").join(""));
    await writeFile(suite, [
      "module TenkeiPaths {", "  import " + main + ".*" + quintImport(directory, input.spec), ...runs, "}", "",
    ].join("\n"));
    await exec(input.executable ?? "quint", [
      "test", suite, "--main=TenkeiPaths", "--match=^tenkei[0-9]+Test$", "--seed=" + (input.seed ?? "42"),
      "--max-samples=1", "--verbosity=1", "--out-itf=" + join(directory, "{test}.itf.json"),
    ], { timeout: Number(positive(input.timeoutMs ?? 120000, "timeoutMs")) });
    const traces = [];
    for (const i of paths.keys()) {
      const trace = await readFile(join(directory, "tenkei" + i + "Test.itf.json"), "utf8");
      if (JSON.parse(trace).states?.length !== maxSteps + 1) throw Error("Incomplete action history " + i);
      traces.push(trace);
    }
    return traces;
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}
