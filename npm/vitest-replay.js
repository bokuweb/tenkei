import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseCLI } from "vitest/node";
import { loadTenkei } from "./dist/npm/node.js";
import { readOracleConfig } from "./dist/ts/config.js";

const vitest = join(dirname(fileURLToPath(import.meta.resolve("vitest/package.json"))), "vitest.mjs");

function* ancestors(start) {
  for (let dir = start; ; dir = dirname(dir)) {
    yield dir;
    if (existsSync(join(dir, ".git")) || dir === dirname(dir)) return;
  }
}

function resolveTest(file) {
  const root = Array.from(ancestors(process.cwd())).at(-1);
  const repo = existsSync(join(root, ".git")) ? root : undefined;
  for (const base of repo ? [repo, process.cwd()] : [process.cwd()]) {
    const path = resolve(base, file);
    if (statSync(path, { throwIfNoEntry: false })?.isFile()) {
      const target = realpathSync(path);
      return { target, cwd: repo ?? dirname(target) };
    }
  }
  throw new Error("oracle-replay: no such test file: " + file);
}

function sameFile(file, target) {
  return typeof file === "string" && existsSync(file) && realpathSync(file) === target;
}

async function selection(prefix) {
  if (prefix === null) return;
  const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) => key.startsWith(prefix + "_")));
  const { selection } = readOracleConfig(await loadTenkei(), environment, { prefix });
  if (selection.kind !== "replay") throw new Error("oracle-replay: incomplete replay variables for " + prefix);
  return { ...selection, prefix };
}

async function discover(target, options, run, scratch) {
  const scope = (options.project ?? []).flatMap(project => ["--project", project]);
  for (const key of ["dir", "root"]) if (options[key]) scope.push("--" + key, resolve(options[key]));
  let found = false;
  for (const dir of ancestors(dirname(target))) {
    for (const name of readdirSync(dir).sort()) {
      if (!/(?:^|[.-])vite(?:st)?(?:[.-][\w-]+)*\.config\.[cm]?[jt]s$/.test(name)) continue;
      found = true;
      const config = join(dir, name);
      const list = join(scratch, "files.json");
      rmSync(list, { force: true });
      const status = await run(["list", "--filesOnly", "--json=" + list, "--config", config, ...scope, target], dir, "ignore");
      if (status === 0 && existsSync(list) && JSON.parse(readFileSync(list, "utf8")).some(t => sameFile(t.file, target))) {
        return config;
      }
    }
  }
  if (found) throw new Error("oracle-replay: no Vitest config includes " + target + ". Specify --config.");
}

export async function replayVitest(args, replayPrefix) {
  const forwarded = [];
  let prefix, config;
  for (let i = 0; i < args.length; i++) {
    const match = /^(--env-prefix|--config|-c|--dir|--root)(?:=(.*))?$/.exec(args[i]);
    if (!match) {
      forwarded.push(args[i]);
      continue;
    }
    const value = match[2] ?? args[++i];
    if (!value || value.startsWith("-")) throw new Error("oracle-replay: missing value for " + match[1]);
    if (match[1] === "--env-prefix") prefix = value;
    else if (match[1] === "--dir" || match[1] === "--root") forwarded.push(match[1], resolve(value));
    else config = resolve(value);
  }
  const { filter, options } = parseCLI(["vitest", "run", ...forwarded]);
  if (filter.length !== 1) throw new Error("oracle-replay: specify one test file");
  const { target, cwd } = resolveTest(filter[0]);
  const index = forwarded.findIndex((value, i) => value === filter[0] &&
    parseCLI(["vitest", "run", ...forwarded.slice(0, i + 1)]).filter.length === 1);
  if (index < 0) throw new Error("oracle-replay: cannot identify the test file");
  forwarded.splice(index, 1);
  const replay = await selection(prefix ?? replayPrefix(null));
  const scratch = mkdtempSync(join(tmpdir(), "oracle-replay-"));
  const env = { ...process.env };
  if (replay) {
    delete env[replay.prefix + "_REPLAY_WITNESS"];
    delete env[replay.prefix + "_REPLAY_WITNESS_MODE"];
  }
  let child;
  const stop = signal => {
    child?.kill(signal);
    rmSync(scratch, { recursive: true, force: true });
    process.kill(process.pid, signal);
  };
  const run = async (argv, cwd, stdio) => {
    child = spawn(process.execPath, [vitest, ...argv], { cwd, stdio, env });
    const [code] = await once(child, "close");
    child = undefined;
    return code ?? 1;
  };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    config ??= await discover(target, options, run, scratch);
    const report = join(scratch, "results.json");
    const flags = config ? ["--config", config] : [];
    if (replay) {
      env.TENKEI_REPLAY_PREFIX = replay.prefix;
      env[replay.prefix + "_REPLAY_WITNESS"] = report;
    } else {
      if (!options.reporter) flags.push("--reporter=default");
      flags.push("--reporter=json", "--outputFile.json=" + report);
    }
    const status = await run(["run", ...flags, ...forwarded, target], config ? dirname(config) : cwd, "inherit");
    const data = existsSync(report) ? readFileSync(report, "utf8") : "";
    let label;
    if (replay) {
      const records = data.split("\n").filter(Boolean).map(line => JSON.parse(line));
      const matches = records.filter(t => t.property === replay.property && t.seed === replay.seed && t.path === replay.path &&
        Number.isSafeInteger(t.numRuns) && t.numRuns > 0 && typeof t.failed === "boolean" && sameFile(t.file, target));
      label = replay.property + " in " + target;
      if (!matches.length) throw new Error("oracle-replay: never ran: " + label);
      if (matches.some(t => t.failed)) {
        process.exitCode = 1;
        console.error("oracle-replay: property failed: " + label);
        return;
      }
      if (status) throw new Error("oracle-replay: ran " + label + " but Vitest exited " + status);
    } else {
      const suite = data && JSON.parse(data).testResults.find(t => sameFile(t.name, target));
      const ran = suite && suite.assertionResults.filter(t => t.status === "passed" || t.status === "failed");
      if (!ran?.length) throw new Error("oracle-replay: never ran: " + target);
      label = ran.length + (ran.length === 1 ? " test in " : " tests in ") + target;
      if (status || ran.some(t => t.status === "failed")) {
        process.exitCode = 1;
        console.error("oracle-replay: failed: " + label);
        return;
      }
    }
    console.log("oracle-replay: passed: " + label);
  } finally {
    process.off("SIGINT", stop);
    process.off("SIGTERM", stop);
    rmSync(scratch, { recursive: true, force: true });
  }
}
