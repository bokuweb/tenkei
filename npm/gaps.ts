import { analyzeInDaemon, stopDaemon } from "./gap-daemon.ts";
import { execFile, execFileSync } from "node:child_process";
import { randomInt } from "node:crypto";
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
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

type Unit = { name: string; start: number; end: number; data?: boolean };
type Analysis = { extra: Edit[]; edits: Edit[]; units: Unit[]; issues: string[] };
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
  const usage = "Usage: tenkei lint [--law-block] <file>...";
  if (args.includes("--help")) return console.log(usage);
  const files = args.filter(arg => arg !== "--law-block");
  if (!files.length) throw new Error("Expected a JavaScript or TypeScript file");
  const wasm = await loadTenkei();
  const issues = files.flatMap(file => {
    const source = read(file);
    const result: Analysis = JSON.parse(wasm.analyzeOracleSource(file, source));
    const declared: string[] = JSON.parse(wasm.lintOracleDeclarations(file, source, files.length < args.length));
    return [...result.issues, ...declared].map(issue => file + ":" + issue);
  });
  if (issues.length) throw new Error(issues.join("\n"));
  console.log(`Checked ${files.length} files.`);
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
    const args = settings.vitest ? [...settings.vitest, resolve(settings.pkg, file), project!] : ["--test", "--test-isolation=none", "--test-timeout=" + settings.testTimeout, "--test-reporter=" + reporter.href, resolve(settings.pkg, file)];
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
    env.TENKEI_GAP_ORDINARY_FILE = String(ordinary);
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
    // Each law is one Node test. A Vitest law can own several, so that runner marks other failures.
    const laws = new Set(events.filter(event => event.kind === "failed").map(event => event.id));
    const failures = existsSync(eventLog + ".failures") ? read(eventLog + ".failures").length : 0;
    const otherFailure = settings.vitest ? existsSync(eventLog + ".other") : !ordinary && failures > laws.size;
    return { ...run, events, work, otherFailure, ordinaryFailure: !run.timeout && existsSync(eventLog + ".ordinary"), loaded: existsSync(patchFile + ".loaded") };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

type OwnsEntry = { source: string; name?: string };

/** Everything after the first # names a function, so `a.ts#Cart.#sum` is a private method. */
function ownsEntry(pkg: string, law: string, entry: string): OwnsEntry {
  const at = entry.indexOf("#");
  const path = at < 0 ? entry : entry.slice(0, at);
  const stat = statSync(resolve(pkg, path), { throwIfNoEntry: false });
  if (!path || !stat?.isFile()) {
    throw new Error(`${law}: owns entry ${entry} ${stat?.isDirectory() ? "names a directory. List its files" : "names no file of the package"}`);
  }
  return { source: local(pkg, path), name: at < 0 ? undefined : entry.slice(at + 1) };
}

/** The bytes an edit changes. An authored `find` can start or end outside the function it changes. */
function changed({ operator, original, replacement, start, end }: Candidate) {
  if (operator !== "authored") return { start, end };
  const before = Buffer.from(original);
  const after = Buffer.from(replacement);
  const limit = Math.min(before.length, after.length);
  let head = 0;
  while (head < limit && before[head] === after[head]) head++;
  let tail = 0;
  while (tail < limit - head && before.at(-1 - tail) === after.at(-1 - tail)) tail++;
  return { start: start + head, end: end - tail };
}

/** Whether an entry lists the innermost unit at an edit. Module data does not list the functions it holds. */
function lists(entry: OwnsEntry, units: Unit[], edit: Candidate) {
  if (entry.source !== edit.source) return false;
  if (entry.name === undefined) return true;
  const within = (start: number, end: number) => {
    const enclosing = units.filter(unit => unit.start <= start && end <= unit.end);
    const inner = Math.max(...enclosing.map(unit => unit.start));
    return enclosing.some(unit => unit.name === entry.name && (!unit.data || unit.start === inner));
  };
  if (edit.operator !== "authored") return within(edit.start, edit.end);
  // An authored edit belongs to the code where its text begins and to every function it changes.
  const { start, end } = changed(edit);
  return within(edit.start, edit.start + 1) || within(start, end) || units.some(unit => unit.name === entry.name &&
    unit.start < end && start < unit.end && (start < unit.start || unit.end < end));
}

async function baseline(settings: Settings, file: string, project?: string) {
  const first = await execute(settings, file, project);
  const repeat = await execute(settings, file, project);
  const passed = first.events.filter(event => event.kind === "passed");
  const registrations = first.events.filter(event => event.kind === "registered");
  // A failing law cannot judge a mutant. Any other failure leaves the file without a verdict.
  const failing = new Set([first, repeat].flatMap(run => run.events.filter(event => event.kind === "failed" && !event.ordinary).map(event => event.id)));
  for (const run of [first, repeat]) {
    if (!run.passed && (run.timeout || run.ordinaryFailure || run.otherFailure || !run.events.some(event => event.kind === "failed") ||
        !run.events.every(event => event.kind !== "failed" || registrations.some(law => law.id === event.id)))) {
      throw new Error(`Baseline failed for ${file}\n${run.output}`);
    }
  }
  for (const event of passed.filter(e => e.ordinary)) {
    registrations.push({ id: event.id, kind: "registered", ordinary: true });
  }
  const ordinary = settings.ordinary && !registrations.length && !file.includes(".oracle.test.");
  if (ordinary) {
    for (const { id } of passed) registrations.push({ id, kind: "registered" });
  }
  const judging = registrations.filter(law => !failing.has(law.id));
  if (!registrations.length || judging.some(law => !passed.some(event => event.id === law.id))) {
    throw new Error("Incomplete baseline for " + file);
  }
  const stable = (events: LawEvent[]) => JSON.stringify(events.filter(event => !failing.has(event.id)));
  if (stable(first.events) !== stable(repeat.events)) {
    throw new Error("Nondeterministic baseline for " + file);
  }
  const skipped = Number(first.output.match(/^# skipped (\d+)$/m)?.[1] ?? 0);
  const unowned = ordinary ? undefined : registrations.find(law => !law.ordinary && !law.owns?.length);
  if (unowned) throw new Error(`${unowned.id} in ${file} needs owns to name the code it judges, such as owns: ["src/x.ts#fn"]`);
  return { file, project, ordinary, passed: passed.length, failed: failing.size, failing: [...failing].sort(), skipped, replays: true, registrations };
}

type Baseline = Awaited<ReturnType<typeof baseline>>;
type Owner = { onlyOrdinary: boolean; file: string; project?: string; ids: Set<string>; failing: string[]; work: WorkEvidence[] };

async function collectOwners(settings: Settings, baselines: Baseline[], source: string, body: string, select: (test: Baseline) => boolean) {
  const owners: Owner[] = [];
  for (const test of baselines) {
    // A test file runs whole, so every passing law in it can detect a mutant.
    const laws = test.registrations.filter(law => !test.failing.includes(law.id));
    if (!laws.length || !select(test)) continue;
    const owner: Owner = {
      onlyOrdinary: laws.every(law => law.ordinary), file: test.file, project: test.project, failing: test.failing,
      ids: new Set(laws.map(law => law.id)), work: [],
    };
    if (laws.some(law => law.work)) {
      const patch = { file: join(settings.pkg, source), body };
      const first = await execute(settings, test.file, test.project, patch, true);
      const second = await execute(settings, test.file, test.project, patch, true);
      if (clean(first, owner) && clean(second, owner) && first.loaded && second.loaded &&
          JSON.stringify(first.work) === JSON.stringify(second.work)) owner.work = first.work;
    }
    owners.push(owner);
  }
  return owners;
}

/** A run that failed only where its baseline already did. */
function clean(run: Awaited<ReturnType<typeof execute>>, { failing }: Owner) {
  const failed = run.events.filter(event => event.kind === "failed");
  return run.passed || (!run.timeout && !run.otherFailure && failed.length > 0 && failed.every(event => failing.includes(event.id)));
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
    passed &&= clean(run, owner) || run.ordinaryFailure;
    if (!run.loaded || run.passed) continue;
    for (const event of run.events) {
      if (event.kind === "failed" && owner.ids.has(event.id)) failures.push({ ...event, file: owner.file, project: owner.project || undefined });
    }
  }
  if (passed && loaded) {
    for (const owner of owners) {
      if (!owner.work.length) continue;
      const measured = await execute(settings, owner.file, owner.project, patch, true);
      if ((!clean(measured, owner) && !measured.ordinaryFailure) || !measured.loaded) continue;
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
    "no-mutants": { type: "boolean", default: false },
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
  if (options.help) return console.log(`Usage: tenkei oracle-gaps [--help] [--package <dir>] [--test <test-file>] [--source <path,...>] [--no-mutants]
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
An owns entry names a file, or one function as src/x.ts#run or src/x.ts#Cart.sum. A surviving mutant in
code that no entry lists is reported as uncovered, a warning. Any oracle that reaches a mutant can detect it.
A law that fails without a mutant judges nothing. Mutants only it owns are blocked and the report is provisional.
Use --no-mutants to run the oracles without testing their coverage. Options that select mutants then have no effect.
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
  const normalize = useVitest && !options.daemon ? anchorScanner(pkg) : undefined;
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
  const broken = baselines.filter(test => test.failing.length);
  for (const { file } of broken) stream("baseline fail " + file);
  stream(broken.length ? `baseline ${broken.length} of ${baselines.length} oracle files failed` : `baseline all ${baselines.length} oracle files pass`);
  const entries = new Map(baselines.flatMap(test => test.registrations).map(law =>
    [law, (law.owns ?? []).map(entry => ownsEntry(pkg, law.id, entry))]));
  const analyses = new Map<string, Promise<Analysis>>();
  const analyze = (source: string) => {
    let analysis = analyses.get(source);
    if (!analysis) {
      const body = read(join(pkg, source));
      analysis = Promise.resolve(options.daemon ? analyzeInDaemon(pkg, source, body, useVitest)
        : wasm.analyzeOracleSource(source, body, normalize)).then(text => JSON.parse(text));
      analyses.set(source, analysis);
    }
    return analysis;
  };
  for (const [law, list] of entries) for (const { source, name } of list) {
    if (name !== undefined && !(await analyze(source)).units.some(unit => unit.name === name)) {
      throw new Error(`${law.id}: owns entry ${source}#${name} names no function in ${source}`);
    }
  }
  const owned = [...entries.values()].flat().map(entry => entry.source);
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
  const bodies = new Map<string, { body: Buffer; units: Unit[]; owners: Owner[]; reaching: () => Promise<Owner[]> }>();
  const listed = (test: Baseline, source: string) => test.registrations.some(law => !test.failing.includes(law.id) &&
    (test.ordinary || law.ordinary || entries.get(law)!.some(entry => entry.source === source)));
  for (const source of options["no-mutants"] ? [] : sources) {
    const body = readFileSync(join(pkg, source));
    const analysis = await analyze(source);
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
    if (edits.length) {
      const text = body.toString();
      let reaching: Promise<Owner[]> | undefined;
      bodies.set(source, {
        body, units: analysis.units,
        owners: await collectOwners(settings, baselines, source, text, test => listed(test, source)),
        // Oracles of other code run only when the owners miss a mutant.
        reaching: () => reaching ??= collectOwners(settings, baselines, source, text, test => !listed(test, source)).then(async owners => {
          const loading: Owner[] = [];
          for (const owner of owners) {
            const run = await execute(settings, owner.file, owner.project, { file: join(pkg, source), body: text });
            if (run.loaded && clean(run, owner)) loading.push(owner);
          }
          return loading;
        }),
      });
    }
    selected.push(...edits);
  }
  if (!options["no-mutants"] && !selected.length && !excluded.length) throw new Error("No matching mutation candidates");
  async function check(candidate: Candidate) {
    const { source } = candidate;
    if (candidate.line === 0) return { ...candidate, outcome: "does-not-apply", laws: [] };
    const { body, units, owners, reaching } = bodies.get(source)!;
    const patch = apply(body, candidate);
    const judge = async (owners: Owner[]): Promise<Judgment> => JSON.parse(wasm.judgeOracleMutation(JSON.stringify(
      [await trial(settings, owners, patch), await trial(settings, owners, patch)])));
    let judgment: Judgment = { outcome: "unreached", laws: [] };
    if (owners.some(owner => !settings.vitest || !owner.onlyOrdinary)) judgment = await judge(owners);
    if (judgment.outcome === "survived" || judgment.outcome === "unreached") {
      const others = await reaching();
      const reached = others.length ? await judge(others) : judgment;
      if (reached.outcome === "killed") judgment = reached;
    }
    if (judgment.outcome === "killed") return { ...candidate, ...judgment };
    const obliged = baselines.flatMap(test => test.registrations.filter(law => (test.ordinary && !law.ordinary) ||
      entries.get(law)!.some(entry => lists(entry, units, candidate))).map(law => !test.failing.includes(law.id)));
    if (!obliged.length) return { ...candidate, ...judgment, outcome: "uncovered" };
    return { ...candidate, ...judgment, outcome: obliged.some(Boolean) ? judgment.outcome : "blocked" };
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
  // A failing law that owns none of the judged code hides no gap.
  const failing = baselines.flatMap(test => test.registrations.filter(law => test.failing.includes(law.id) &&
    entries.get(law)!.some(entry => sources.includes(entry.source))).map(law => `- ${law.id} in ${test.file}`));
  const nondeterministic = results.filter(m => m.outcome === "nondeterministic").map(m => m.id);
  const report = { options: { pkg, sources, project, seed, contexts, noStore: !store.stats.enabled, noMutants: options["no-mutants"] }, evidence: store.stats, baseline: baselines,
    provisional: store.stats.mismatches.length > 0 || failing.length > 0, nondeterministic, excluded, results };
  const uncovered = results.filter(result => result.outcome === "uncovered");
  const gaps = results.filter(result => result.outcome !== "killed" && result.outcome !== "uncovered");
  const line = (result: Candidate & Judgment) => `- ${result.id} at line ${result.line} (${result.operator}) ${result.outcome}`;
  const summary = (options["no-mutants"] ? `Oracle coverage not tested, seed ${seed}`
    : `${results.length} mutants, ${results.length - gaps.length - uncovered.length} killed, ${gaps.length} gaps, seed ${seed}`) +
    (uncovered.length ? `, ${uncovered.length} uncovered` : "") + (failing.length ? `, ${failing.length} failing laws (provisional)` : "") +
    (typecheck ? `, ${excluded.length} excluded by TypeScript` : "");
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "results.json"), JSON.stringify(report, null, 2) + "\n");
  writeFileSync(join(out, "summary.md"), ["# Tenkei mutation check", "", summary, "",
    ...gaps.map(line), "",
    ...(uncovered.length ? ["## Uncovered code", "", "No owns entry lists this code.", "", ...uncovered.map(line), ""] : []),
    ...(failing.length ? ["## Laws that fail without a mutant", "", ...failing, ""] : [])].join("\n"));
  console.log(summary + ". Report " + join(out, "summary.md"));
  if (store.stats.mismatches.length) throw Error("Cache audit disagreed for " + store.stats.mismatches.join(", "));
  stream(`done completed, ${gaps.length} gaps, report ${join(out, "summary.md")}`);
}
