import { analyzeInDaemon, stopDaemon } from "./gap-daemon.ts";
import { execFile, execFileSync } from "node:child_process";
import { randomInt } from "node:crypto";
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { projectCheck } from "./gap-project.ts";
import { createGapStore } from "./gap-store.ts";
import { workFailure, type WorkEvidence } from "./gap-work.ts";
import type { Patch } from "./gap-hook.ts";
import { anchorScanner, authored, candidates, changedLines, failedKeys, local, sample, type Candidate, type Edit } from "./gap-catalog.ts";
import { loadTenkei } from "./node.ts";

type Analysis = { extra: Edit[]; edits: Edit[]; issues: string[] };
type LawEvent = {
  id: string; kind: "registered" | "passed" | "failed" | "replay"; owns?: string[]; work?: { ratio: number };
  ordinary?: boolean; checkpoint?: string; difference?: string; path?: string; unit?: string; seed?: number; law?: string;
};
type Judgment = { outcome: string; laws: string[] };
type Settings = {
  explicit?: boolean; vitest?: string[];
  ordinary: boolean; pkg: string; seed: string; timeout: number; testTimeout: number; prefix: string;
};

const hook = new URL(import.meta.url.endsWith(".ts") ? "./gap-hook.ts" : "./gap-hook.js", import.meta.url);
const reporter = new URL(import.meta.url.endsWith(".ts") ? "./gap-reporter.ts" : "./gap-reporter.js", import.meta.url);
const read = (file: string) => readFileSync(file, "utf8");
const stream = (line: string) => console.error("oracle-gaps: " + line.replace(/[\r\n]+/g, " "));
function readLog<T>(file: string): T[] {
  return read(file).split("\n").filter(Boolean).map(line => JSON.parse(line));
}

export async function runLint(args: string[]) {
  if (args.includes("--help")) return console.log("Usage: tenkei lint <file>...");
  if (!args.length) throw new Error("Expected a JavaScript or TypeScript file");
  const wasm = await loadTenkei();
  const issues = args.flatMap(file => {
    const result: Analysis = JSON.parse(wasm.analyzeOracleSource(file, read(file)));
    return result.issues.map(issue => file + ":" + issue);
  });
  if (issues.length) throw new Error(issues.join("\n"));
  console.log(`Checked ${args.length} files.`);
}

function discoverVitest(settings: Settings, args: string[]): { file: string; project: string }[] {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-tests-"));
  const list = join(dir, "files.json");
  try {
    execFileSync(process.execPath, args, {
      cwd: settings.pkg, timeout: settings.timeout,
      env: { ...process.env, TENKEI_ORDINARY: String(settings.ordinary || !!settings.explicit), TENKEI_TEST_LIST: list, TENKEI_ORACLE_TEST_TIMEOUT: String(settings.testTimeout) },
    });
    return JSON.parse(read(list));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

async function execute(settings: Settings, file: string, project: string | undefined, patch?: Patch, count = false) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-gap-"));
  const eventLog = join(dir, "events.jsonl");
  const patchFile = join(dir, "patch.json");
  try {
    const ordinary = settings.ordinary && !file.includes(".oracle.test.");
    const args = settings.vitest ? [...settings.vitest, resolve(settings.pkg, file), project!] : ["--test", "--test-isolation=none", "--test-timeout=" + settings.testTimeout, "--test-reporter=" + (ordinary ? reporter.href : "tap"), resolve(settings.pkg, file)];
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    delete env.TENKEI_PATCH;
    for (const key of Object.keys(env)) {
      if (key.startsWith(settings.prefix + "_") || key.startsWith("ORACLE_")) delete env[key];
    }
    env[settings.prefix + "_SEED"] = settings.seed;
    if (project) env.TENKEI_GAP_PROJECT = project;
    else delete env.TENKEI_GAP_PROJECT;
    env.TENKEI_GAP_SEED = settings.seed;
    env.TENKEI_ORDINARY = String(settings.ordinary);
    env.TENKEI_ORACLE_EVENTS = eventLog;
    env.TENKEI_ORACLE_TEST_TIMEOUT = String(settings.testTimeout);
    if (count) env.TENKEI_COUNT_WORK = "1";
    else delete env.TENKEI_COUNT_WORK;
    writeFileSync(eventLog, "");
    if (patch) {
      writeFileSync(patchFile, JSON.stringify(patch));
      if (!settings.vitest) args.unshift("--import", hook.href);
      env.TENKEI_PATCH = patchFile;
    }
    const run = await new Promise<{ passed: boolean; timeout: boolean; output: string }>((done, reject) => {
      execFile(process.execPath, args, {
        cwd: settings.pkg, env, timeout: settings.timeout, killSignal: "SIGKILL", maxBuffer: 8 << 20,
      }, (error, stdout, stderr) => {
        if (typeof error?.code === "string") return reject(error);
        const timeout = !!error?.killed || existsSync(eventLog + ".timeout") || /failureType: 'testTimeoutFailure'/.test(stdout);
        done({ passed: !error, timeout, output: stdout + stderr });
      });
    });
    const events = readLog<LawEvent>(eventLog);
    if (!settings.vitest && ordinary && !events.some(event => event.kind === "registered")) {
      for (const event of events) {
        Object.assign(event, { law: event.id, path: "0", seed: Number(settings.seed) });
      }
    }
    const work = count && existsSync(eventLog + ".work") ? readLog<WorkEvidence>(eventLog + ".work") : [];
    return { ...run, events, work, ordinaryFailure: !run.timeout && existsSync(eventLog + ".ordinary"), loaded: existsSync(patchFile + ".loaded") };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

async function baseline(settings: Settings, file: string, project?: string) {
  const first = await execute(settings, file, project);
  const repeat = await execute(settings, file, project);
  const passed = first.events.filter(event => event.kind === "passed");
  const registrations = first.events.filter(event => event.kind === "registered");
  for (const run of [first, repeat]) {
    if (!run.passed) throw new Error(`Baseline failed for ${file}\n${run.output}`);
  }
  for (const event of passed.filter(e => e.ordinary)) {
    registrations.push({ id: event.id, kind: "registered", ordinary: true });
  }
  const ordinary = settings.ordinary && !registrations.length && !file.includes(".oracle.test.");
  if (ordinary) {
    for (const { id } of passed) registrations.push({ id, kind: "registered" });
  }
  if (!passed.length || !registrations.length || registrations.some(law => !passed.some(event => event.id === law.id))) {
    throw new Error("Incomplete baseline for " + file);
  }
  if (JSON.stringify(first.events) !== JSON.stringify(repeat.events)) {
    throw new Error("Nondeterministic baseline for " + file);
  }
  const skipped = Number(first.output.match(/^# skipped (\d+)$/m)?.[1] ?? 0);
  return { file, project, ordinary, passed: passed.length, failed: 0, skipped, replays: true, registrations };
}

type Baseline = Awaited<ReturnType<typeof baseline>>;
type Owner = { onlyOrdinary: boolean; file: string; project?: string; ids: Set<string>; work: WorkEvidence[] };

async function collectOwners(settings: Settings, baselines: Baseline[], source: string, body: string) {
  const owners: Owner[] = [];
  for (const test of baselines) {
    const laws = test.ordinary ? test.registrations : test.registrations.filter(law => law.ordinary || law.owns?.some(file => local(settings.pkg, file) === source));
    if (!laws.length) continue;
    const owner: Owner = {
      onlyOrdinary: laws.every(law => law.ordinary), file: test.file, project: test.project,
      ids: new Set(laws.map(law => law.id)), work: [],
    };
    if (laws.some(law => law.work)) {
      const patch = { file: join(settings.pkg, source), body };
      const first = await execute(settings, test.file, test.project, patch, true);
      const second = await execute(settings, test.file, test.project, patch, true);
      if (first.passed && second.passed && first.loaded && second.loaded &&
          JSON.stringify(first.work) === JSON.stringify(second.work)) owner.work = first.work;
    }
    owners.push(owner);
  }
  return owners;
}

async function trial(settings: Settings, owners: Owner[], patch: Patch) {
  const failures = [];
  let loaded = false;
  let timeout = false;
  let passed = true;
  for (const owner of owners) {
    const run = await execute(settings, owner.file, owner.project, patch);
    loaded ||= run.loaded && !owner.onlyOrdinary;
    timeout ||= run.timeout;
    passed &&= run.passed || run.ordinaryFailure;
    if (!run.loaded || run.passed) continue;
    for (const event of run.events) {
      if (event.kind === "failed" && owner.ids.has(event.id)) failures.push({ ...event, file: owner.file, project: owner.project || undefined });
    }
  }
  if (passed && loaded) {
    for (const owner of owners) {
      if (!owner.work.length) continue;
      const measured = await execute(settings, owner.file, owner.project, patch, true);
      if ((!measured.passed && !measured.ordinaryFailure) || !measured.loaded) continue;
      for (const event of workFailure(owner.work, measured.work)) {
        if (owner.ids.has(event.id)) failures.push({ ...event, file: owner.file, project: owner.project || undefined });
      }
    }
  }
  return { loaded, passed: passed && !failures.length, timeout, failures };
}

function positive(value: string, option: string) {
  if (!/^[1-9]\d*$/.test(value) || Number(value) > 2147483647) throw new Error("Invalid " + option);
  return Number(value);
}

export function parseGapOptions(args: string[]) {
  // Node interprets a separate negative number as an option.
  const normalized: string[] = [];
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === "--seed" && /^-\d+$/.test(args[i + 1])) normalized.push("--seed=" + args[++i]);
    else normalized.push(arg);
  }
  const { values: options } = parseArgs({ args: normalized, options: {
    help: { type: "boolean" },
    project: { type: "string" },
    config: { type: "string" },
    pool: { type: "string" },
    tsconfig: { type: "string" },
    "first-limit": { type: "string" },
    "mutant-limit": { type: "string" },
    package: { type: "string", default: "." },
    source: { type: "string", multiple: true },
    test: { type: "string", multiple: true },
    out: { type: "string" },
    mutants: { type: "string" },
    "test-timeout": { type: "string", default: "65000" },
    seed: { type: "string" },
    contexts: { type: "string", default: "1" },
    "env-prefix": { type: "string", default: "ORACLE" },
    "no-store": { type: "boolean" },
    store: { type: "boolean" },
    input: { type: "string", multiple: true },
    daemon: { type: "boolean" },
    "stop-daemon": { type: "boolean" },
    ordinary: { type: "boolean", default: false },
    "audit-reuse": { type: "string" },
    "hang-limit": { type: "string", default: "60000" },
    "diff-base": { type: "string" },
    "gaps-of": { type: "string" },
    only: { type: "string", multiple: true },
    sample: { type: "string" },
    "sample-seed": { type: "string" },
  } });
  if (options.daemon && options["no-store"]) throw Error("--no-store conflicts with --daemon");
  if (options.help || options["stop-daemon"]) return options;
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(options["env-prefix"])) throw Error("Invalid --env-prefix");
  if (options.seed !== undefined && (!options.seed.trim() || !Number.isSafeInteger(Number(options.seed)))) {
    throw Error("Invalid --seed");
  }
  const audit = options["audit-reuse"];
  if (audit !== undefined && (!/^(?:0?\.\d+|1(?:\.0*)?)$/.test(audit) || Number(audit) <= 0)) {
    throw Error("Invalid --audit-reuse");
  }
  if (options["no-store"] && options.store) throw Error("--no-store conflicts with --store");
  if (options.pool !== undefined && !["threads", "forks"].includes(options.pool)) throw new Error("Invalid --pool");
  for (const key of ["sample", "contexts", "hang-limit", "test-timeout"] as const) {
    if (options[key] !== undefined) positive(options[key], "--" + key);
  }
  for (const key of ["first-limit", "mutant-limit"] as const) {
    const value = options[key];
    if (value === undefined) continue;
    if (!/^[1-9]\d*$/.test(value)) throw new Error("Invalid --" + key);
  }
  if (options.project !== undefined && options.tsconfig !== undefined) throw new Error("Use either --project or --tsconfig");
  const config = options.project ?? options.tsconfig;
  if (config === "") throw new Error("Expected a TypeScript configuration file");
  return options;
}

export async function runGaps(args: string[]) {
  const options = parseGapOptions(args);
  if (options.help) return console.log(`Usage: tenkei oracle-gaps [--help] [--package <dir>] [--test <test-file>] [--source <path,...>]
  [--out <dir>] [--seed <number>] [--env-prefix <name>] [--contexts <count>] [--ordinary] [--no-store | --store | --audit-reuse <fraction>] [--input <file>]
  [--only <id,...>] [--mutants <dir|file>] [--gaps-of <dir|results.json>] [--diff-base <revision>]
  [--config <vitest.config.ts>] [--pool threads|forks]
  [--project <tsconfig.json> | --tsconfig <file>] [--daemon | --stop-daemon] [--sample <count>] [--sample-seed <seed>] [--test-timeout <ms>] [--hang-limit <ms>]
       tenkei oracle-gaps start [check options]
       tenkei oracle-gaps watch --log <path> [--pid <n>] [--from-line <n>]
       tenkei oracle-gaps stop --pid <n> [--log <path>] | --log <path>

start runs a check in the background and prints its pid and log. watch waits for the next baseline failure,
gap or done line after <log>.cursor, and exits 1 if the run (--pid) ended without done. stop ends the run and
the processes it started. A check reports these lines on stderr, each starting with "oracle-gaps: ".

Use --config or --pool for Vitest *.oracle.test.* and *.oracle.property.test.* files.
Use --test for other names. Vitest checks work bounds for instrumented laws.
Vitest --sample shuffles operator edits in source order, keeping all authored mutants.
--sample-seed opts into Tenkei's seeded selection instead.
Retired flags --first-limit and --mutant-limit accept positive milliseconds and have no effect.
Use --project or --tsconfig to exclude mutations with TypeScript errors in the project before runtime trials.
Sources and tests resolve from the package. Without --test, Tenkei runs *.oracle.test.* files.
Use --ordinary to include ordinary Node or Vitest tests, and --store for reuse with known inputs. Fresh runs are the default. A completed report may contain gaps.`);
  const config = options.project ?? options.tsconfig;
  const pkg = realpathSync(options.package);
  if (options["stop-daemon"]) {
    console.log(await stopDaemon(pkg) ? "Stopped gap daemon" : "Gap daemon was not running");
    return;
  }
  for (const key of ["first-limit", "mutant-limit"] as const) {
    if (options[key]) console.warn("oracle-gaps: --" + key + " is retired and has no effect");
  }
  const reuse = !options["no-store"] && (options.store || options["audit-reuse"] !== undefined);
  if (!reuse && options.input) throw Error("--input requires --store or --audit-reuse");
  const out = options.out ? resolve(options.out) : join(pkg, "gaps");
  const seed = options.seed ?? String(randomInt(0, 2147483648));
  const contexts = positive(options.contexts, "--contexts");
  const useVitest = options.config !== undefined || options.pool !== undefined;
  const settings: Settings = {
    explicit: !!options.test, vitest: useVitest ? [fileURLToPath(new URL("./gap-vitest.js", import.meta.url)),
      options.config === undefined ? "" : join(pkg, local(pkg, options.config)), options.pool ?? ""] : undefined,
    ordinary: options.ordinary, pkg, seed, timeout: positive(options["hang-limit"], "--hang-limit"),
    testTimeout: positive(options["test-timeout"], "--test-timeout"), prefix: options["env-prefix"],
  };
  const only = new Set(options.only?.flatMap(value => value.includes("#") ? [value] : value.split(",")));
  if (options["gaps-of"]) for (const key of failedKeys(options["gaps-of"], pkg)) only.add(key);
  if (!only.size && options["gaps-of"]) throw new Error("The supplied report contains no gaps");
  const wasm = await loadTenkei();
  const pattern = options.ordinary ? "**/*.test.{js,ts,mjs,mts,cjs,cts}" : "**/*.oracle.test.{js,ts,mjs,mts,cjs,cts}";
  const requested = options.test?.map(file => local(pkg, file));
  const tests: { file: string; project?: string }[] = settings.vitest
    ? discoverVitest(settings, settings.vitest).map(spec => ({ ...spec, file: local(pkg, spec.file) }))
      .filter(spec => !requested || requested.includes(spec.file))
    : (requested ?? globSync(pattern, {
      cwd: pkg, exclude: ["**/node_modules/**", "**/target/**", "**/dist/**"],
    })).map(file => ({ file }));
  for (const file of requested ?? []) {
    if (!tests.some(test => test.file === file)) throw new Error("No configured test for " + file);
  }
  if (!tests.length) throw new Error("No oracle tests found. Specify --test <file>.");
  const project = config && local(pkg, config);
  const typecheck = project ? projectCheck(join(pkg, project)) : undefined;
  const excluded: (Candidate & { diagnostic: string })[] = [];
  const baselines: Baseline[] = [];
  tests.sort((a, b) => a.file.localeCompare(b.file) || (a.project ?? "").localeCompare(b.project ?? ""));
  for (const { file, project } of tests) baselines.push(await baseline(settings, local(pkg, file), project).catch(error => {
    stream("baseline fail " + file);
    throw error;
  }));
  stream(`baseline all ${baselines.length} oracle files pass`);
  const owned = baselines.flatMap(test => test.registrations.flatMap(law => law.owns ?? []));
  const catalog = options.mutants ? authored(pkg, options.mutants) : [];
  const names = options.source?.flatMap(value => value.split(",")) ?? [...owned, ...catalog.map(entry => entry.source)];
  const sources = [...new Set(names.map(file => local(pkg, file)))];
  using survey = useVitest && options.sample && options["sample-seed"] === undefined
    ? new wasm.OracleSurvey() : undefined;
  if (!survey) sources.sort();
  function apply(body: Buffer, { source, start, end, replacement }: Candidate): Patch {
    return { file: join(pkg, source), body: body.subarray(0, start).toString() + replacement + body.subarray(end).toString() };
  }
  const selected: Candidate[] = [];
  const bodies = new Map<string, { body: Buffer; owners: Owner[] }>();
  const normalize = useVitest && !options.daemon ? anchorScanner(pkg) : undefined;
  for (const source of sources) {
    const body = readFileSync(join(pkg, source));
    const analysis: Analysis = JSON.parse(options.daemon
      ? await analyzeInDaemon(pkg, source, body.toString(), useVitest)
      : wasm.analyzeOracleSource(source, body.toString(), normalize));
    let edits = candidates(source, useVitest ? analysis.edits.concat(analysis.extra) : analysis.edits);
    const matches = (edit: Candidate) => !only.size || only.has(edit.key) ||
      (edit.legacyKey !== undefined && only.has(edit.legacyKey)) || only.has(edit.id) || only.has(edit.operator);
    edits = edits.filter(matches);
    if (survey) {
      const order = Uint32Array.from(edits, (_, index) => index);
      survey.shuffle(order);
      edits = Array.from(order.subarray(0, Number(options.sample)), index => edits[index]);
    }
    edits.push(...catalog.filter(entry => entry.source === source && matches(entry)));
    if (options["diff-base"]) edits = edits.filter(changedLines(pkg, options["diff-base"], source));
    if (options.sample && !survey) edits = sample(edits, options["sample-seed"] ?? seed, positive(options.sample, "--sample"));
    if (typecheck) edits = edits.filter(edit => {
      if (!edit.line) return true;
      const diagnostic = typecheck(apply(body, edit));
      if (!diagnostic) return true;
      excluded.push({ ...edit, diagnostic });
      return false;
    });
    if (edits.length) bodies.set(source, {
      body, owners: await collectOwners(settings, baselines, source, body.toString()),
    });
    selected.push(...edits);
  }
  if (!selected.length && !excluded.length) throw new Error("No matching mutation candidates");
  async function check(candidate: Candidate) {
    const { source } = candidate;
    if (candidate.line === 0) return { ...candidate, outcome: "does-not-apply", laws: [] };
    const { body, owners } = bodies.get(source)!;
    if (!owners.length || (settings.vitest && owners.every(owner => owner.onlyOrdinary))) return { ...candidate, outcome: "unowned", laws: [] };
    const patch = apply(body, candidate);
    const runs = [await trial(settings, owners, patch), await trial(settings, owners, patch)];
    const judgment: Judgment = JSON.parse(wasm.judgeOracleMutation(JSON.stringify(runs)));
    return { ...candidate, ...judgment };
  }
  const store = createGapStore({
    pkg, out, settings: { ...settings, baselines },
    noStore: !reuse, inputs: options.input, auditReuse: reuse ? options["audit-reuse"] : undefined,
  });
  const results = new Array<Candidate & Judgment>(selected.length);
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(contexts, selected.length) }, async () => {
    while (next < selected.length) {
      const index = next++;
      const { id, outcome } = results[index] = await store.check(selected[index], check);
      if (!["killed", "uncovered", "unowned"].includes(outcome)) stream(`gap ${id} ${outcome}`);
    }
  }));
  store.finish();
  const nondeterministic = results.filter(m => m.outcome === "nondeterministic").map(m => m.id);
  const report = { options: { pkg, sources, project, seed, contexts, noStore: !store.stats.enabled }, evidence: store.stats, baseline: baselines,
    provisional: store.stats.mismatches.length > 0, nondeterministic, excluded, results };
  const gaps = results.filter(result => result.outcome !== "killed");
  const summary = `${results.length} mutants, ${results.length - gaps.length} killed, ${gaps.length} gaps, seed ${seed}` +
    (typecheck ? `, ${excluded.length} excluded by TypeScript` : "");
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "results.json"), JSON.stringify(report, null, 2) + "\n");
  writeFileSync(join(out, "summary.md"), ["# Tenkei mutation check", "", summary, "",
    ...gaps.map(gap => `- ${gap.id} at line ${gap.line} (${gap.operator}) ${gap.outcome}`), ""].join("\n"));
  console.log(summary + ". Report " + join(out, "summary.md"));
  if (store.stats.mismatches.length) throw Error("Cache audit disagreed for " + store.stats.mismatches.join(", "));
  stream(`done completed, ${gaps.length} gaps, report ${join(out, "summary.md")}`);
}
