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

async function outputDirectory(): Promise<string> {
  for (const directory of new Set([tmpdir(), "/tmp"])) {
    if (!directory.includes(".")) return mkdtemp(join(directory, "tenkei-quint-"));
  }
  throw new Error("Quint 0.33.1 needs a dot-free directory for multiple ITF traces");
}

export async function generateQuintTraces(input: QuintHistorySource): Promise<string[]> {
  const output = await outputDirectory();
  try {
    const args = [
      "test" in input ? "test" : "run",
      input.spec,
      `--seed=${input.seed ?? "1"}`,
      `--out-itf=${join(output, "history.itf.json")}`,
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

type QuintReplay = {
  module: string;
  /** Trusted action expressions, including the initial action. Return null for unsupported histories. */
  actions(commands: readonly Json[]): readonly string[] | null;
  checkpoints?(steps: readonly Step[]): readonly Checkpoint[];
  executable?: string;
  timeoutMs?: number;
} & ({ spec: string } | { source: string });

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
    const directory = await outputDirectory();
    try {
      const spec = join(directory, "candidate.qnt");
      let imported = "";
      if (specPath !== null) {
        const path = relative(directory, specPath.slice(0, -4));
        if (isAbsolute(path) || /["\r\n]/.test(path)) {
          throw new Error("Quint replay cannot represent this relative specification path");
        }
        imported = ` from "${path.split(sep).join("/")}"`;
      }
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
