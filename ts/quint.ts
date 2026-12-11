import { execFile } from "node:child_process";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { promisify } from "node:util";

type Spec = {
  spec: string;
  main?: string;
  seed?: string;
  executable?: string;
};

export type QuintHistorySource = Spec & (
  | { test: string }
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

    await exec(input.executable ?? "quint", args);
    const files = (await readdir(output)).filter((name) => /^history\d*\.itf\.json$/.test(name));
    if (files.length === 0) throw new Error("Quint emitted no traces");
    files.sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
    return await Promise.all(files.map((name) => readFile(join(output, name), "utf8")));
  } finally {
    await rm(output, { recursive: true, force: true });
  }
}
