import { analyzeInDaemon, stopDaemon } from "./gap-daemon.ts";
import { execFile, spawnSync } from "node:child_process";
import { createHash, randomInt } from "node:crypto";
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { projectCheck } from "./gap-project.ts";
import type { ReadEvent } from "./gap-reads.ts";
import { diagnose, forced, reaches, renderSummary, seenIn, together, adviceFor, type Diagnosis, type Reach, type Seen } from "./gap-diagnosis.ts";
import { noteLines, typeNotes } from "./gap-typecheck.ts";
import type { ReachedBy } from "./gap-reach.ts";
import type { Failure } from "./gap-reporter.ts";
import { Hosts, type Host, type RunEnvironment } from "./gap-vitest-hosts.ts";
import { createGapStore, isolateEnvironment, type GapStore } from "./gap-store.ts";
import { assignments, escapePattern, launcher, quote, repositoryPath } from "./shell.ts";
import { moreWork, workFailure, type WorkEvidence } from "./gap-work.ts";
import type { Patch } from "./gap-hook.ts";
import { anchorScanner, authored, candidates, changedLines, failedKeys, local, sample, type Candidate, type Edit } from "./gap-catalog.ts";
import { loadTenkei } from "./node.ts";

type Unit = { name: string; start: number; end: number; data?: boolean };
type Analysis = { extra: Edit[]; edits: Edit[]; units: Unit[]; issues: string[] };
type LawEvent = {
  id: string; kind: "registered" | "passed" | "failed" | "replay"; owns?: string[]; work?: { ratio: number };
  ordinary?: boolean; random?: boolean; checkpoint?: string; difference?: string; path?: string; unit?: string; seed?: number; law?: string;
};
type Judgment = {
  outcome: string; laws: string[]; evidence?: unknown[];
  cause?: string; replay?: string;
} & Diagnosis;
type Settings = {
  explicit?: boolean; vitest?: string[]; hosts?: Hosts; compiled?: string;
  ordinary: boolean; pkg: string; seed: string; timeout: number; budget: number; config?: string; testTimeout: number; prefix: string;
  /** The user chose the seed, so a random campaign gives the same histories every time. */
  seeded: boolean;
  /** Present when results can be stored. It learns what each run read. */
  observe?: GapStore["observe"];
};

const sibling = (path: string) => new URL(path + (import.meta.url.endsWith(".ts") ? ".ts" : ".js"), import.meta.url);
const preload = sibling("./gap-preload");
const reads = sibling("./gap-reads");
const clock = sibling("../ts/node-clock");
const reporter = sibling("./gap-reporter");
const read = (file: string) => readFileSync(file, "utf8");
const digest = (body: Buffer) => createHash("sha256").update(body).digest("hex");
const stream = (line: string) => console.error("oracle-gaps: " + line.replace(/[\r\n]+/g, " "));
function readLog<T>(file: string): T[] {
  return read(file).split("\n").filter(Boolean).map(line => JSON.parse(line));
}

/** The environment of every run. */
function baseEnvironment(settings: Settings) {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (key.startsWith(settings.prefix + "_") || key.startsWith("ORACLE_")) delete env[key];
  }
  // Vitest would add the failures of every mutant to the summary of the CI step.
  for (const key of ["GITHUB_STEP_SUMMARY", "NODE_TEST_CONTEXT", "TENKEI_PATCH", "TENKEI_REACH", "TENKEI_READS", "TENKEI_CHILD", "TENKEI_COUNT_WORK", "TENKEI_OBSERVE", "TENKEI_GAP_PROJECT"]) delete env[key];
  env[settings.prefix + "_SEED"] = settings.seed;
  // Every run loads the same modules. Node checks their text before it uses a compiled copy.
  if (settings.compiled) env.NODE_COMPILE_CACHE ??= settings.compiled;
  env.TENKEI_GAP_SEED = settings.seed;
  env.TENKEI_ORDINARY = String(settings.ordinary);
  env.TENKEI_ORACLE_TEST_TIMEOUT = String(settings.testTimeout);
  return env;
}

async function discoverVitest(settings: Settings): Promise<{ file: string; project: string }[]> {
  return settings.hosts!.use(undefined, async host => {
    const list = join(host.dir, "files.json");
    const { passed, output } = await host.run({ TENKEI_ORDINARY: String(settings.ordinary || !!settings.explicit), TENKEI_TEST_LIST: list });
    if (!passed) throw new Error("Vitest could not list its test files\n" + output);
    return JSON.parse(read(list));
  });
}

/** Kill a run with its children. A Vitest fork in an endless loop outlives its parent. */
function killTree(root: number) {
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/T", "/F", "/PID", String(root)], { stdio: "ignore" });
    return;
  }
  const rows = (spawnSync("ps", ["-A", "-o", "pid=,ppid="], { encoding: "utf8" }).stdout ?? "")
    .split("\n").map(row => row.trim().split(/\s+/).map(Number));
  const tree = new Set([root]);
  for (const parent of tree) for (const [pid, ppid] of rows) if (ppid === parent) tree.add(pid);
  for (const pid of tree) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {}
  }
}

async function runNode(settings: Settings, file: string, run: RunEnvironment, limit: number) {
  const args = ["--test", "--test-isolation=none", "--test-timeout=" + settings.testTimeout, "--test-reporter=" + reporter.href, resolve(settings.pkg, file)];
  // It replaces clock functions, which a test can keep a reference to.
  if (run.TENKEI_COUNT_WORK) args.unshift("--import", clock.href);
  if (run.TENKEI_PATCH || run.TENKEI_READS) args.unshift("--require", fileURLToPath(preload));
  const env = { ...baseEnvironment(settings), ...Object.fromEntries(Object.entries(run).filter(([, value]) => value !== null)) } as NodeJS.ProcessEnv;
  const start = performance.now();
  return new Promise<{ passed: boolean; stale: boolean; stopped: boolean; ms: number; output: string }>((done, reject) => {
    let stopped = false;
    let ms = 0;
    const child = execFile(process.execPath, args, { cwd: settings.pkg, env, maxBuffer: 8 << 20 }, (error, stdout, stderr) => {
      clearTimeout(timer);
      if (typeof error?.code === "string") return reject(error);
      done({ passed: !error, stale: false, stopped, ms, output: stdout + stderr });
    });
    // A process that a test left behind can hold these open after the run ends.
    const close = () => {
      child.stdout?.destroy();
      child.stderr?.destroy();
    };
    child.once("exit", () => {
      ms = Math.ceil(performance.now() - start);
      clearTimeout(timer);
      timer = setTimeout(close, 5000);
    });
    let timer = setTimeout(() => {
      if (child.pid && child.exitCode === null && child.signalCode === null) {
        stopped = true;
        killTree(child.pid);
      }
      close();
    }, limit);
  });
}

type Limits = { count?: boolean; reach?: boolean; observe?: boolean; limit?: number };

async function execute(settings: Settings, file: string, project: string | undefined, patch?: Patch, limits?: Limits) {
  if (!settings.hosts) return observeRun(settings, file, project, patch, limits);
  // What a host read for one file must not count for another.
  const key = settings.observe ? JSON.stringify([file, project]) : "";
  const observed = (host: Host) => observeRun(settings, file, project, patch, limits, host);
  const run = await settings.hosts.use(key, observed);
  return run.stale ? settings.hosts.use(key, observed, true) : run;
}

async function observeRun(settings: Settings, file: string, project: string | undefined, patch?: Patch, { count = false, reach = false, observe = false, limit = settings.timeout }: Limits = {}, host?: Host) {
  const dir = mkdtempSync(host ? join(host.dir, "run-") : join(tmpdir(), "tenkei-gap-"));
  const eventLog = join(dir, "events.jsonl");
  const patchFile = join(dir, "patch.json");
  try {
    const ordinary = settings.ordinary && !file.includes(".oracle.test.");
    const env: RunEnvironment = {
      TENKEI_ORDINARY: String(settings.ordinary), TENKEI_GAP_ORDINARY_FILE: String(ordinary), TENKEI_GAP_PROJECT: project || null,
      TENKEI_ORACLE_EVENTS: eventLog, TENKEI_COUNT_WORK: count ? "1" : null, TENKEI_OBSERVE: observe ? eventLog + ".observed" : null, TENKEI_READS: settings.observe ? eventLog + ".reads" : null,
      TENKEI_PATCH: patch ? patchFile : null, TENKEI_REACH: patch && reach ? eventLog + ".entered" : null, TENKEI_TEST_LIST: null,
    };
    writeFileSync(eventLog, "");
    if (patch) {
      // Module initialization can precede the first law, which defines the counter.
      const body = count ? (await loadTenkei()).instrumentOracleWork(patch.file, patch.body)
        .replaceAll("__tenkeiGapEvaluation()", "globalThis.__tenkeiGapEvaluation?.()") : patch.body;
      writeFileSync(patchFile, JSON.stringify({ ...patch, body }));
    }
    const run = host ? await host.run(env, { file: resolve(settings.pkg, file), project: project ?? "", limit })
      : await runNode(settings, file, env, Math.min(limit, settings.timeout));
    const timeout = run.stopped || existsSync(eventLog + ".timeout") || (!host && /failureType: 'testTimeoutFailure'/.test(run.output));
    const reads = [host?.reads, eventLog + ".reads"].flatMap(log => log && existsSync(log) ? readLog<ReadEvent>(log) : []);
    settings.observe?.(reads, host?.temporary ?? [dir]);
    const events = readLog<LawEvent>(eventLog);
    if (!settings.vitest && ordinary && !events.some(event => event.kind === "registered")) {
      for (const event of events) {
        Object.assign(event, { law: event.id, path: "0", seed: Number(settings.seed) });
      }
    }
    const work = count && existsSync(eventLog + ".work") ? readLog<WorkEvidence>(eventLog + ".work") : [];
    // Each law is one Node test. A Vitest law can own several, so that runner marks other failures.
    const laws = new Set(events.filter(event => event.kind === "failed").map(event => event.id));
    const optional = <T>(suffix: string) => existsSync(eventLog + suffix) ? readLog<T>(eventLog + suffix) : [];
    const failures = optional<Failure>(".failures");
    const otherFailure = settings.vitest ? existsSync(eventLog + ".other") : !ordinary && failures.length > laws.size;
    const entered = seenIn(optional<ReachedBy>(".entered"));
    const observed = Object.fromEntries(optional<[string, string, string]>(".observed").map(([id, unit, digest]) => [JSON.stringify([id, unit]), digest]));
    return { ...run, timeout, events, work, entered, observed, failures, otherFailure, ordinaryFailure: !timeout && existsSync(eventLog + ".ordinary"), loaded: existsSync(patchFile + ".loaded") };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** Work on `count` items at a time. The first failure starts no further item. */
async function each<T>(count: number, items: T[], work: (item: T, index: number) => Promise<void>) {
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(count, items.length) }, async () => {
    while (next < items.length) {
      const index = next++;
      await work(items[index], index).catch(error => {
        next = items.length;
        throw error;
      });
    }
  }));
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
  const first = await execute(settings, file, project, undefined, { observe: true });
  const repeat = await execute(settings, file, project, undefined, { observe: true });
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
  return { file, project, ordinary, passed: passed.length, failed: failing.size, failing: [...failing].sort(), skipped, replays: true, registrations,
    /** Digests of what each law observed, if both runs agree. */
    observed: Object.fromEntries(Object.entries(first.observed).filter(([unit, digest]) => repeat.observed[unit] === digest)),
    unstable: [...new Set(Object.entries(first.observed).filter(([unit, digest]) => repeat.observed[unit] !== digest).map(([unit]) => JSON.parse(unit)[0] as string))],
    ms: Math.max(first.ms, repeat.ms) };
}

type Baseline = Awaited<ReturnType<typeof baseline>>;
type Owner = {
  test: Baseline; onlyOrdinary: boolean; ids: Set<string>; work: WorkEvidence[];
  /** What a passing run reached, or undefined when it is unknown. */
  entered?: Seen;
  /** The part of it that each law reached. */
  reached?: Map<string, Seen>;
  /** Evaluations of every law in two equal runs, for a survivor. */
  counts?: Promise<WorkEvidence[] | undefined>;
  /** The longest clean run that counted evaluations, which is slower than a plain one. */
  countMs: number;
};
type Run = Awaited<ReturnType<typeof execute>>;

async function collectOwners(settings: Settings, store: GapStore, baselines: Baseline[], patch: Patch, reach: Reach | undefined, select: (test: Baseline) => boolean) {
  const owners: Owner[] = [];
  for (const test of baselines) {
    // A test file runs whole, so every passing law in it can detect a mutant.
    const laws = test.registrations.filter(law => !test.failing.includes(law.id));
    if (!laws.length || !select(test)) continue;
    const owner: Owner = { test, onlyOrdinary: laws.every(law => law.ordinary), ids: new Set(laws.map(law => law.id)), work: [], countMs: 0 };
    const { reached, work, countMs } = await store.unit(["owner", test.file, test.project, [...owner.ids], test.failing, patch, reach?.source], async () => {
      const seen: Pick<Owner, "reached" | "work" | "countMs"> = { work: [], countMs: 0 };
      if (reach) {
        const run = await execute(settings, test.file, test.project, { ...patch, body: reach.source }, { reach: true });
        if (run.loaded && together(run.entered.values()).regions.has(-1) && clean(run, owner)) seen.reached = run.entered;
      }
      if (laws.some(law => law.work)) {
        const first = await execute(settings, test.file, test.project, patch, { count: true });
        const second = await execute(settings, test.file, test.project, patch, { count: true });
        if (clean(first, owner) && clean(second, owner) && first.loaded && second.loaded &&
            JSON.stringify(first.work) === JSON.stringify(second.work)) seen.work = first.work.filter(law => law.ratio !== undefined);
        seen.countMs = Math.max(first.ms, second.ms);
      }
      return seen;
    }, seen => seen.reached && { ...seen, reached: Array.from(seen.reached, ([law, seen]) => [law, pack(seen)] as const) },
    saved => ({ ...saved, reached: new Map(saved.reached.map(([law, seen]) => [law, unpack(seen)])) }));
    Object.assign(owner, { reached, entered: reached && together(reached.values()), work, countMs });
    owners.push(owner);
  }
  return owners;
}

const pack = ({ regions, conditions, comparisons }: Seen) => ({
  regions: [...regions], conditions: Array.from(conditions, ([index, values]) => [index, [...values]] as const),
  comparisons: Array.from(comparisons, ([index, { differs, operands }]) => [index, { differs: [...differs], operands }] as const),
});
const unpack = ({ regions, conditions, comparisons }: ReturnType<typeof pack>): Seen => ({
  regions: new Set(regions), conditions: new Map(conditions.map(([index, values]) => [index, new Set(values)])),
  comparisons: new Map(comparisons.map(([index, { differs, operands }]) => [index, { differs: new Set(differs), operands }])),
});

/** A run that failed only where its baseline already did. */
function clean(run: Run, { test }: Owner) {
  const failed = run.events.filter(event => event.kind === "failed");
  return run.passed || (!run.timeout && !run.otherFailure && failed.length > 0 && failed.every(event => test.failing.includes(event.id)));
}

/** Runs one mutant. Time beyond twice each test file's baseline comes out of one budget. */
function budgeted(settings: Settings, patch: Patch, clear: Patch) {
  let left = settings.budget;
  return async (owner: Owner, { count = false, observe = false }: Pick<Limits, "count" | "observe"> = {}) => {
    const { file, project, ms } = owner.test;
    let allowance = 2 * (count ? owner.countMs : ms);
    let run = await execute(settings, file, project, patch, { count, observe, limit: allowance + left });
    if (run.stopped || run.ms > allowance) {
      // The machine can be slower now than during the baseline. Charge only the mutant's own time.
      const now = await execute(settings, file, project, clear, { count });
      if (2 * now.ms > allowance) {
        allowance = 2 * now.ms;
        if (run.stopped) run = await execute(settings, file, project, patch, { count, observe, limit: allowance + left });
      }
    }
    if (run.stopped) throw new OutOfTime(owner, run);
    left -= Math.max(0, run.ms - allowance);
    return run;
  };
}

/** Reach agreement shows that the code took another path, not that its result is wrong. */
const behavioral = (law: string) => law !== "reach agreement";

/** Explain runs that failed without a law. */
function unjudged(failures: Failure[]): Partial<Judgment> {
  for (const [kind, outcome] of [["test", "crashed"], ["framework", "framework-error"], ["setup", "setup-error"]] as const) {
    const found = failures.filter(failure => failure.kind === kind);
    if (found.length) return { outcome, detail: found[0].message.slice(0, 300), by: [...new Set(found.map(failure => failure.test).filter(Boolean))] };
  }
  return {};
}

async function counted(settings: Settings, owner: Owner, clear: Patch) {
  const runs = [1, 2].map(() => execute(settings, owner.test.file, owner.test.project, clear, { count: true }));
  const [first, second] = await Promise.all(runs);
  return clean(first, owner) && clean(second, owner) && JSON.stringify(first.work) === JSON.stringify(second.work) ? first.work : undefined;
}

class OutOfTime extends Error {
  owner: Owner;
  run: Run;
  constructor(owner: Owner, run: Run) {
    super("out of time");
    this.owner = owner;
    this.run = run;
  }
}

/** Runs the law that was next when time ran out, without the mutant. */
function replayCommand({ pkg, seed, prefix, vitest, config }: Settings, { owner: { test }, run }: OutOfTime) {
  const ended = new Set(run.events.filter(event => event.kind === "passed" || event.kind === "failed").map(event => event.id));
  const next = run.events.find(event => event.kind === "registered" && !ended.has(event.id))?.id;
  // oracle-replay looks for the file from the repository first.
  const path = vitest ? repositoryPath(join(pkg, test.file), pkg) : test.file;
  const file = quote(path.startsWith("-") ? "./" + path : path);
  const words = vitest ? [launcher(), "oracle-replay", file, "--root ."] : ["node", "--test"];
  if (vitest && config) words.push("--config", quote(config));
  if (vitest && test.project) words.push("--project", quote(test.project));
  if (next && vitest) words.push("-t", quote(`(?:^| )${escapePattern(next)}(?: |$)`));
  if (next && !vitest) words.push("--test-name-pattern", quote(`^${escapePattern(next)}$`));
  if (!vitest) words.push(file);
  return assignments({ [prefix + "_SEED"]: seed }) + words.join(" ");
}

function witnesses({ test, ids }: Owner, events: { id: string }[]) {
  return events.filter(event => ids.has(event.id)).map(event => ({ ...event, file: test.file, project: test.project || undefined }));
}

async function trial(run: ReturnType<typeof budgeted>, observed: [Owner, Run][], loaded: boolean) {
  const failures = [];
  let timeout = false;
  let passed = true;
  for (const [owner, result] of observed) {
    loaded ||= result.loaded && !owner.onlyOrdinary;
    timeout ||= result.timeout;
    passed &&= clean(result, owner) || result.ordinaryFailure;
    if (result.loaded && !result.passed) failures.push(...witnesses(owner, result.events.filter(event => event.kind === "failed")));
  }
  if (passed && loaded) {
    for (const [owner] of observed) {
      if (!owner.work.length) continue;
      const measured = await run(owner, { count: true });
      if ((!clean(measured, owner) && !measured.ordinaryFailure) || !measured.loaded) continue;
      failures.push(...witnesses(owner, workFailure(owner.work, measured.work.filter(law => law.ratio !== undefined))));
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
    contexts: { type: "string", default: String(Math.min(16, Math.max(2, availableParallelism() - 2))) },
    "env-prefix": { type: "string", default: "ORACLE" },
    "no-store": { type: "boolean" },
    store: { type: "boolean" },
    input: { type: "string", multiple: true },
    "drop-env": { type: "string", multiple: true },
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
    "mutant-budget": { type: "string", default: "10000" },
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
  for (const name of ["store", "input", "drop-env"] as const) {
    if (options["no-store"] && options[name]) throw Error(`--no-store conflicts with --${name}`);
  }
  if (options.pool !== undefined && !["threads", "forks"].includes(options.pool)) throw new Error("Invalid --pool");
  for (const key of ["sample", "contexts", "hang-limit", "test-timeout", "mutant-budget"] as const) {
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
  [--out <dir>] [--seed <number>] [--env-prefix <name>] [--contexts <count>] [--ordinary] [--no-store | --store | --audit-reuse <fraction>] [--input <file>] [--drop-env <name>]
  [--only <id,...>] [--mutants <dir|file>] [--gaps-of <dir|results.json>] [--diff-base <revision>]
  [--config <vitest.config.ts>] [--pool threads|forks]
  [--project <tsconfig.json> | --tsconfig <file>] [--daemon | --stop-daemon] [--sample <count>] [--sample-seed <seed>] [--test-timeout <ms>] [--hang-limit <ms>]
  [--mutant-budget <ms>]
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
A mutant runs only the test files that enter its function, owners first. The first reproduced violation ends its runs.
A mutant whose runs take --mutant-budget (10000 ms) longer than twice their time without it is a timeout. The summary
gives a command that runs the law that was next without the mutant. --hang-limit still limits each run.
--contexts limits how many test files and mutants run at the same time, by default two fewer than the CPUs, from 2 to 16.
Several runs of one test file can overlap. Use --contexts 1 if a test needs a fixed port, file or database for itself.
Use --no-mutants to run the oracles without testing their coverage. Options that select mutants then have no effect.
Use --ordinary to include ordinary Node or Vitest tests, and --store for reuse with known inputs. Fresh runs are the default.
A stored result is reused while every file that its runs read, all of node_modules and the environment stay the same. A run that
starts a process or loads native code depends on every file of the repository. Results live in the user cache directory, so
worktrees and clones share them. A stored check runs its oracles without shell and agent session variables such as OLDPWD. Use --drop-env to remove others. A completed report may contain gaps.`);
  const config = options.project ?? options.tsconfig;
  const pkg = realpathSync(options.package);
  if (options["stop-daemon"]) {
    console.log(await stopDaemon(pkg) ? "Stopped gap daemon" : "Gap daemon was not running");
    return;
  }
  for (const key of ["first-limit", "mutant-limit"] as const) {
    if (options[key]) console.warn("oracle-gaps: --" + key + " is retired and has no effect");
  }
  const reuse = !options["no-store"];
  if (reuse) isolateEnvironment(pkg, options["drop-env"]);
  const out = options.out ? resolve(options.out) : join(pkg, "gaps");
  // Only results of the same histories can be reused.
  const seed = options.seed ?? (reuse ? "1" : String(randomInt(0, 2147483648)));
  const contexts = positive(options.contexts, "--contexts");
  const useVitest = options.config !== undefined || options.pool !== undefined;
  const settings: Settings = {
    explicit: !!options.test, seeded: options.seed !== undefined, vitest: useVitest ? [fileURLToPath(new URL("./gap-vitest.js", import.meta.url)),
      options.config === undefined ? "" : join(pkg, local(pkg, options.config)), options.pool ?? ""] : undefined,
    budget: positive(options["mutant-budget"], "--mutant-budget"), config: options.config,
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
  const store = createGapStore({
    pkg, out, settings: { ...settings }, vitest: useVitest,
    noStore: !reuse, inputs: options.input, auditReuse: options["audit-reuse"],
  });
  if (store.stats.enabled) settings.observe = store.observe;
  const unstored = () => store.stats.problem && stream("note results are not stored: " + store.stats.problem);
  unstored();
  const compiled = settings.compiled = mkdtempSync(join(tmpdir(), "tenkei-compiled-"));
  using _ = { [Symbol.dispose]: () => rmSync(compiled, { recursive: true, force: true }) };
  await using hosts = settings.vitest ? new Hosts({
    args: [...(settings.observe ? ["--import", reads.href] : []), ...settings.vitest], cwd: pkg, env: baseEnvironment(settings), timeout: settings.timeout, kill: killTree,
  }, contexts) : undefined;
  settings.hosts = hosts;
  const tests: { file: string; project?: string }[] = settings.vitest
    ? (await discoverVitest(settings)).map(spec => ({ ...spec, file: local(pkg, spec.file) }))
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
  // --tsconfig already stops at a type error.
  const types = project ? undefined : typeNotes(pkg, tests.map(test => test.file)).then(found => {
    const lines = noteLines(found);
    for (const line of lines.slice(0, 20)) stream("note typecheck: " + line);
    if (lines.length > 20) stream(`note typecheck: ${lines.length - 20} more in summary.md`);
    return { found, lines };
  });
  const baselines: Baseline[] = [];
  tests.sort((a, b) => a.file.localeCompare(b.file) || (a.project ?? "").localeCompare(b.project ?? ""));
  await each(contexts, tests, async ({ file, project }, index) => {
    baselines[index] = await store.unit(["baseline", file, project], () => baseline(settings, local(pkg, file), project),
      test => test.failing.length ? undefined : test, test => test).catch(error => {
      stream("baseline fail " + file);
      throw error;
    });
  });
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
  const bodies = new Map<string, { body: Buffer; units: Unit[]; reach?: Reach; owners: Owner[]; reaching: () => Promise<Owner[]> }>();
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
      const clear = { file: join(pkg, source), body: text };
      // An authored mutant can change code outside the function that holds its text.
      const reach: Reach | undefined = edits.some(edit => edit.operator !== "authored")
        ? JSON.parse(wasm.instrumentOracleReach(source, text)) : undefined;
      let reaching: Promise<Owner[]> | undefined;
      bodies.set(source, {
        body, units: analysis.units, reach,
        owners: await collectOwners(settings, store, baselines, clear, reach, test => listed(test, source)),
        // Oracles of other code run only when the owners miss a mutant.
        reaching: () => reaching ??= collectOwners(settings, store, baselines, clear, reach, test => !listed(test, source)).then(async owners => {
          const loading: Owner[] = [];
          for (const owner of owners) {
            if (owner.entered) {
              loading.push(owner);
              continue;
            }
            const run = await execute(settings, owner.test.file, owner.test.project, clear);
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
    const { body, units, reach, owners, reaching } = bodies.get(source)!;
    const clear = { file: join(pkg, source), body: body.toString() };
    const run = budgeted(settings, apply(body, candidate), clear);
    const obliged = baselines.flatMap(test => test.registrations.filter(law => (test.ordinary && !law.ordinary) ||
      entries.get(law)!.some(entry => lists(entry, units, candidate))).map(law => ({ test, passes: !test.failing.includes(law.id) })));
    // Measured times vary between checks, and the order decides which laws the report names.
    // A file that never saw the value that a forced condition changes runs last, not never: its laws can still time or count.
    const opposite = forced(candidate, reach);
    const rank = ({ test, ids, entered }: Owner) => [obliged.some(law => law.test === test) ? 0 : 1,
      opposite && entered && !entered.conditions.get(opposite.index)?.has(opposite.wanted) ? 1 : 0, ids.size];
    const ordered = (owners: Owner[]) => owners.map(owner => ({ owner, rank: rank(owner) }))
      .sort((a, b) => a.rank[0] - b.rank[0] || a.rank[1] - b.rank[1] || a.rank[2] - b.rank[2]).map(({ owner }) => owner);
    const enters = ({ entered }: Owner) => reaches(candidate, reach, entered);
    /** Why these violations do not count as a detection. */
    const weak = ({ laws, evidence }: Judgment) => !laws.some(behavioral) ? "agreement-only-kill"
      : !settings.seeded && (evidence as { random?: boolean }[]).every(witness => witness.random) ? "random-only-kill" : undefined;
    /** The passing laws that reach the mutant. Code outside every law counts for each of them. */
    const judges = ({ reached, ids }: Owner) => !reached || (reached.has("") && reaches(candidate, reach, reached.get("")))
      ? [...ids] : [...ids].filter(id => reached.has(id) && reaches(candidate, reach, reached.get(id)));
    /** These laws, if none of them observes the same in two runs without the mutant. */
    const indeterminate = (running: Owner[]) => {
      const laws = running.filter(owner => !owner.onlyOrdinary).flatMap(owner => judges(owner).map(id => ({ id, test: owner.test })));
      const steady = ({ id, test }: typeof laws[number]) => !test.unstable.includes(id) || Object.keys(test.observed).some(unit => JSON.parse(unit)[0] === id);
      return laws.some(steady) ? [] : [...new Set(laws.map(({ id }) => id))];
    };
    // Nothing explains a mutant that no law has to detect.
    const explained = obliged.some(law => law.passes);
    const decide = async (observed: [Owner, Run, Run][], loaded: boolean): Promise<Judgment> => JSON.parse(wasm.judgeOracleMutation(JSON.stringify([
      await trial(run, observed.map(([owner, first]) => [owner, first]), loaded),
      await trial(run, observed.map(([owner, , repeat]) => [owner, repeat]), loaded),
    ])));
    const judge = async (owners: Owner[]): Promise<Judgment> => {
      const running = ordered(owners.filter(enters));
      // A file that loads the module but never enters the function cannot see the mutant.
      const loaded = owners.some(owner => !enters(owner) && !owner.onlyOrdinary);
      if (!running.length) return { outcome: "unreached", laws: [], evidence: [] };
      // Everything that decides the verdict, except the files that the runs read and the time they take.
      const plan = [digest(body), loaded, running.map(({ test, onlyOrdinary, ids, work }) => [test.file, test.project, onlyOrdinary, [...ids], test.failing, work, test.observed]), indeterminate(running), explained];
      return store.check(candidate, () => observe(running, loaded), plan);
    };
    const observe = async (running: Owner[], loaded: boolean): Promise<Judgment> => {
      try {
        const firsts: [Owner, Run, Run?][] = [];
        for (const owner of running) {
          const first = await run(owner);
          let repeat: Run | undefined;
          if (first.loaded && !first.timeout && first.events.some(event => event.kind === "failed" && !event.ordinary && owner.ids.has(event.id))) {
            repeat = await run(owner);
            const judgment = await decide([[owner, first, repeat]], false);
            if (judgment.outcome === "killed" && !weak(judgment)) return judgment;
          }
          firsts.push([owner, first, repeat]);
        }
        const observed: [Owner, Run, Run][] = [];
        for (const [owner, first, repeat] of firsts) observed.push([owner, first, repeat ?? await run(owner, { observe: true })]);
        const judgment = await decide(observed, loaded);
        if (judgment.outcome === "killed") judgment.outcome = weak(judgment) ?? "killed";
        if (judgment.outcome === "invalid") return { ...judgment, ...unjudged(observed.flatMap(([, first]) => first.failures)) };
        if (judgment.outcome !== "survived" || !explained) return judgment;
        const changed = observed.flatMap(([{ test }, , repeat]) => Object.entries(test.observed)
          .flatMap(([unit, digest]) => repeat.observed[unit] === digest ? [] : [JSON.parse(unit)[0] as string]));
        if (changed.length) return { ...judgment, changed: [...new Set(changed)] };
        const unstable = indeterminate(running);
        if (unstable.length) return { ...judgment, unstable };
        for (const owner of running) {
          if (owner.onlyOrdinary) continue;
          const before = await (owner.counts ??= counted(settings, owner, clear));
          const work = before && moreWork(before, (await run(owner, { count: true })).work);
          if (work) return { ...judgment, work };
        }
        return judgment;
      } catch (error) {
        if (!(error instanceof OutOfTime)) throw error;
        return { outcome: "timeout", laws: [], evidence: [], cause: error.message, replay: replayCommand(settings, error) };
      }
    };
    let judgment: Judgment = { outcome: "unreached", laws: [] };
    if (owners.some(owner => !settings.vitest || !owner.onlyOrdinary)) judgment = await judge(owners);
    if (judgment.outcome === "survived" || judgment.outcome === "unreached") {
      const others = await reaching();
      const reached = others.length ? await judge(others) : judgment;
      if (reached.laws.length) judgment = reached;
    }
    if (judgment.outcome === "killed") return { ...candidate, ...judgment };
    if (!obliged.length) return { ...candidate, ...judgment, outcome: "uncovered" };
    if (!explained) return { ...candidate, ...judgment, outcome: "blocked" };
    const judging = owners.filter(owner => enters(owner) && judges(owner).length);
    if (judgment.outcome === "survived" && !judging.length && owners.some(enters)) return { ...candidate, ...judgment, outcome: "blocked" };
    // A law that fails without a mutant judges nothing, so what it saw explains nothing.
    const seen = ({ reached, ids }: Owner) => reached && together(["", ...ids].flatMap(id => reached.get(id) ?? []));
    const cause = judgment.outcome === "survived" ? diagnose(candidate, judgment, reach, judging.map(seen)) : {};
    return { ...candidate, ...judgment, ...cause };
  }
  const results = new Array<Candidate & Judgment>(selected.length);
  await each(contexts, selected, async (candidate, index) => {
    const { id, outcome, class: reason } = results[index] = await check(candidate);
    if (!["killed", "uncovered", "unowned"].includes(outcome)) stream(`gap ${id} ${outcome}${reason ? " " + reason : ""}`);
  });
  const stored = store.stats.enabled;
  store.finish();
  if (stored) unstored();
  // A failing law that owns none of the judged code hides no gap.
  const failing = baselines.flatMap(test => test.registrations.filter(law => test.failing.includes(law.id) &&
    entries.get(law)!.some(entry => sources.includes(entry.source))).map(law => `- ${law.id} in ${test.file}`));
  const nondeterministic = results.filter(m => m.outcome === "nondeterministic").map(m => m.id);
  const typed = await types;
  const report = { options: { pkg, sources, project, seed, contexts, noStore: !store.stats.enabled, noMutants: options["no-mutants"] }, evidence: store.stats, typecheck: typed?.found, baseline: baselines.map(({ observed, ...test }) => test),
    provisional: store.stats.mismatches.length > 0 || failing.length > 0, nondeterministic, excluded,
    results: results.map(result => result.outcome === "killed" ? result : { ...result, advice: adviceFor(result) }) };
  const uncovered = results.filter(result => result.outcome === "uncovered");
  const gaps = results.filter(result => result.outcome !== "killed" && result.outcome !== "uncovered");
  const summary = (options["no-mutants"] ? `Oracle coverage not tested, seed ${seed}`
    : `${results.length} mutants, ${results.length - gaps.length - uncovered.length} killed, ${gaps.length} gaps, seed ${seed}`) +
    (uncovered.length ? `, ${uncovered.length} uncovered` : "") + (failing.length ? `, ${failing.length} failing laws (provisional)` : "") +
    (typecheck ? `, ${excluded.length} excluded by TypeScript` : "");
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "results.json"), JSON.stringify(report, null, 2) + "\n");
  writeFileSync(join(out, "summary.md"), renderSummary({
    pkg, summary, gaps, uncovered, killed: results.filter(result => result.outcome === "killed"), failing, notes: typed?.lines.map(line => "- " + line) ?? [],
    place: edit => {
      const inner = bodies.get(edit.source)?.units.filter(unit => unit.start <= edit.start && edit.start < unit.end).sort((a, b) => b.start - a.start)[0];
      return edit.source + (inner ? "#" + inner.name : "");
    },
    owners: edit => [...new Set(baselines.filter(test => test.registrations.some(law =>
      entries.get(law)!.some(entry => lists(entry, bodies.get(edit.source)?.units ?? [], edit)))).map(test => test.file))],
  }));
  console.log(summary + ". Report " + join(out, "summary.md"));
  if (store.stats.mismatches.length) throw Error("Cache audit disagreed for " + store.stats.mismatches.join(", "));
  stream(`done completed, ${gaps.length} gaps, report ${join(out, "summary.md")}`);
}
