import { execFileSync, spawnSync } from "node:child_process";
import { globSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual, parseArgs } from "node:util";
import { proofScope } from "./anneal.ts";
import { local } from "./gap-catalog.ts";
import { hash, saveCase, type Regression } from "./law-evidence.ts";
import { loadTenkei, type ConformanceReport } from "./node.ts";

type Contract = { file: string; id: string; owns: string[]; invariants?: string[]; authority: string; modelCheck?: { step: string; maxSteps: number } };
type Visit = { unit?: string; path: string; observations: string[] };
type Completed = { kind: "completed"; contract: Contract; count: number; visits: Visit[] };
type RustCheck = { backend: string; subject: string; status: string; detail: string };
type Evidence = Completed | { kind: "registered"; file: string; id: string }
  | { kind: "regression"; file: string; id: string; visit?: Visit }
  | { kind: "nondeterministic"; id: string; field: string; path: string; step: string }
  | { kind: "violation"; id: string; witness: Regression["witness"]; artifact?: string }
  | { kind: "conformance"; file: string; report: ConformanceReport }
  | { kind: "rust"; check: RustCheck };

const read = (file: string) => readFileSync(file, "utf8");
const json = (value: unknown) => JSON.stringify(value, null, 2) + "\n";
const key = ({ file, id }: Pick<Contract, "file" | "id">) => file + "#" + id;
const wasm = await loadTenkei();

function projectEnvironment() {
  const env = { ...process.env };
  for (const name of Object.keys(env)) {
    if (name.startsWith("ORACLE_") || name.startsWith("TENKEI_ORACLE_")) delete env[name];
  }
  for (const name of ["NODE_TEST_CONTEXT", "TENKEI_QUINT", "TENKEI_RUST", "TENKEI_RECORD_DIR", "TENKEI_REGRESSION",
    "TENKEI_SAVE_FAILURES", "TENKEI_EXPECT_CASE", "TENKEI_REPLAY_SIBLINGS", "TENKEI_STRICT", "TENKEI_VERIFICATION", "TENKEI_PATCH", "TENKEI_COUNT_WORK"]) {
    delete env[name];
  }
  return { ...env, ORACLE_SEED: "42" };
}

function run(args: string[], env: NodeJS.ProcessEnv) {
  const result = spawnSync(process.execPath, args, { env, encoding: "utf8", maxBuffer: 32 << 20 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw Error((result.stdout + result.stderr).trim() || "Command failed " + args[0]);
  return result.stdout;
}

function regression(source: string): Regression {
  const item: Regression = JSON.parse(wasm.parseRegressionCase(read(source)));
  if (local(process.cwd(), item.file) !== item.file) throw Error("Expected a project-relative test path");
  return item;
}

function testFile(file: string, settings: NodeJS.ProcessEnv, evidence: Evidence[]) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-laws-"));
  const path = join(dir, "evidence");
  try {
    writeFileSync(path, "");
    const output = run(["--test", "--test-reporter=tap", "--", file], { ...projectEnvironment(), ...settings, TENKEI_VERIFICATION: path });
    if (/^# (?:skipped|todo) [1-9]/m.test(output)) throw Error("Skipped tests in " + file);
  } finally {
    try {
      for (const line of read(path).split("\n").filter(Boolean)) evidence.push(JSON.parse(line));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
}

class Reproduced extends Error {}

function replay(file: string, strict = false) {
  const item = regression(file);
  const events: Evidence[] = [];
  try {
    testFile(item.file, { TENKEI_REGRESSION: resolve(file), TENKEI_STRICT: strict ? "1" : "0" }, events);
  } catch (error) {
    const failed = events.find(e => e.kind === "violation");
    if (failed && !isDeepStrictEqual(failed.witness, item.witness)) {
      throw Error("Different failure for " + file + ": " + JSON.stringify(failed.witness));
    }
    if (failed) throw new Reproduced("Reproduced " + item.property + " at " + failed.witness.checkpoint + ": " + failed.witness.difference);
    throw error;
  }
  const record = events.find(e => e.kind === "regression");
  if (!record || record.file !== item.file || record.id !== item.property || (strict && !record.visit)) {
    throw Error("Regression never ran " + file);
  }
  return record.visit;
}

function compareVisits(first: Completed[], repeat: Completed[]) {
  for (const [i, row] of first.entries()) {
    const other = repeat[i];
    const name = key(row.contract);
    if (!other || name !== key(other.contract)) throw Error("Changed registration " + name);
    for (const [j, sample] of row.visits.entries()) {
      const next = other.visits[j];
      const route = name + " " + (sample.unit ?? "enumerated") + " path " + sample.path;
      if (!next) throw Error("Missing history " + route);
      for (const field of Object.keys(sample) as (keyof Visit)[]) {
        if (isDeepStrictEqual(sample[field], next[field])) continue;
        const index = field === "observations" ? sample.observations.findIndex((value, n) => next.observations[n] !== value) : -1;
        const step = field === "observations" ? " step " + (index < 0 ? sample.observations.length : index) : "";
        throw Error("Nondeterministic " + field + " at " + route + step);
      }
    }
  }
  if (!isDeepStrictEqual(first, repeat)) throw Error("Nondeterministic law results across processes");
}

function checkBase(manifest: string, base: string, approved?: string) {
  const git = (...args: string[]) => execFileSync("git", args, { encoding: "utf8" }).trim();
  const revision = git("rev-parse", "--verify", "--end-of-options", base + "^{commit}");
  const path = git("rev-parse", "--show-prefix");
  const previous = git("show", revision + ":" + path + local(process.cwd(), manifest));
  const current = read(manifest);
  const changes = JSON.parse(wasm.lawChanges(previous, current));
  const tracked = git("ls-tree", "-r", "--name-only", revision, "--", "regressions").split("\n");
  const currentCases = new Set(globSync("regressions/*.json"));
  for (const file of tracked.filter(name => /^regressions\/[^/]+\.json$/.test(name))) {
    const before = git("show", revision + ":" + path + file);
    const after = currentCases.has(file) ? read(file).trim() : null;
    if (before !== after) changes.push({ field: "regression", file, before: hash(before), after: after && hash(after) });
  }
  const approval = hash(JSON.stringify([previous, current.trim(), changes]));
  return { revision, changes, approval, accepted: changes.length === 0 || approved === approval };
}

function verifiedRustCheck(row: RustCheck) {
  if (typeof row?.detail !== "string" || !row.detail.trim()) return false;
  if (row.backend === "kani") {
    return row.status === "verified" && (row.subject === "bounded_harness" || row.subject === "bounded_comparison");
  }
  if (row.backend !== "anneal") return false;
  const scope = proofScope(JSON.parse(row.detail));
  if (row.status !== scope.kind + "_verified") return false;
  if (row.subject === "direct_request") return true;
  return (row.subject === "isolated_function" || row.subject === "reconstructed_decision")
    && scope.kind === "selected_unit" && scope.roots.length === 1 && !scope.instances.length && !scope.stubs.length;
}

function collect(files: string[], events: Evidence[], flags: { strict?: boolean; full?: boolean }, proof: boolean) {
  const start = events.length;
  const rust = new Map<string, RustCheck[]>();
  for (const file of files) {
    const offset = events.length;
    testFile(file, {
      TENKEI_STRICT: flags.strict ? "1" : "0", TENKEI_SAVE_FAILURES: ".tenkei/cases",
      ...(flags.full && { TENKEI_QUINT: "live" }), ...(proof && { TENKEI_RUST: "prove" }),
    }, events);
    const checks: RustCheck[] = [];
    for (const event of events.slice(offset)) {
      if (event.kind !== "rust") continue;
      if (!verifiedRustCheck(event.check)) throw Error("Invalid Rust verification evidence in " + file);
      checks.push(event.check);
    }
    // Concurrent checks may finish in a different order. Keep duplicate counts per file.
    rust.set(file, checks.sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b), "en")));
  }
  const batch = events.slice(start);
  const registered = batch.flatMap(e => e.kind === "registered" ? [key(e)] : []).sort();
  const completed = batch.filter(e => e.kind === "completed").sort((a, b) => key(a.contract).localeCompare(key(b.contract), "en"));
  if (!completed.length || !isDeepStrictEqual(registered, completed.map(row => key(row.contract)).sort())
      || files.some(file => !completed.some(row => row.contract.file === file))) throw Error("Law manifest has incomplete executions");
  if (flags.strict && completed.some(row => !row.count || row.visits.length !== row.count)) {
    throw Error("Missing strict history evidence");
  }
  return { completed, rust };
}

function checkModels(cli: string, contracts: Contract[]) {
  const models = [];
  for (const law of contracts) {
    if (!law.modelCheck) continue;
    const { step, maxSteps } = law.modelCheck;
    for (const invariant of law.invariants ?? []) {
      const result = JSON.parse(run([cli, "verify", law.authority, "--invariant", invariant, "--step", step,
        "--max-steps", String(maxSteps), "--timeout-ms", "120000"], projectEnvironment()));
      if (result.status !== "verified") throw Error("Expected a verified model");
      models.push({ spec: law.authority, invariant, step, maxSteps, status: "bounded" });
    }
  }
  if (!models.length) throw Error("No declared Quint model checks");
  return models;
}

function checkMutations(cli: string, files: string[], full = false) {
  const env = { ...projectEnvironment(), ...(full && { TENKEI_QUINT: "live" }) };
  run([cli, "oracle-gaps", "--no-store", "--seed", "42", ...files.flatMap(file => ["--test", file])], env);
  const gaps = JSON.parse(read("gaps/results.json"));
  if (gaps.options.seed !== "42" || gaps.provisional !== false || gaps.excluded.length || gaps.nondeterministic.length ||
      !gaps.results.length || files.some(file => !gaps.baseline.some((test: {file: string; passed: number; skipped: number; failed: number; replays: boolean}) =>
        test.file === file && test.passed > 0 && test.skipped === 0 && test.failed === 0 && test.replays))) throw Error("Incomplete mutation evidence");
  const listed = gaps.results.filter((result: { outcome: string }) => result.outcome !== "uncovered");
  if (!listed.length) throw Error("Incomplete mutation evidence");
  for (const result of listed) {
    if (result.outcome !== "killed" || !result.laws.length) throw Error("Gap at " + result.id + ". See gaps/summary.md");
  }
  return { detected: listed.length, uncovered: gaps.results.length - listed.length };
}

export async function verifyLaws(command: string, args: string[], cli: string) {
  if (command === "promote" || command === "replay-case") {
    if (args.length !== 1) throw Error(command + " requires a case file");
    if (command === "promote") console.log(saveCase("regressions", regression(args[0])));
    else {
      try {
        replay(args[0]);
      } catch (error) {
        if (!(error instanceof Reproduced)) throw error;
        process.exitCode = 1;
        return console.error(error.message);
      }
      console.log("Passed regression " + args[0]);
    }
    return;
  }
  const { values: flags } = parseArgs({ args, options: {
    test: { type: "string", multiple: true }, manifest: { type: "string", default: "laws.json" },
    base: { type: "string" }, approve: { type: "string" }, update: { type: "boolean" },
    "compare-only": { type: "boolean" }, strict: { type: "boolean" }, gaps: { type: "boolean" },
    full: { type: "boolean" }, json: { type: "boolean" }, report: { type: "string" },
    previous: { type: "string" }, require: { type: "string", multiple: true },
  } });
  const stages = ["contract", "baseline", "determinism", "regressions", "lint", "mutations", "conformance", "quint", "anneal", "kani"];
  const checks: Record<string, { status: "not_run" | "passed" | "failed"; detail: unknown }> =
    Object.fromEntries(stages.map(name => [name, { status: "not_run", detail: {} }]));
  const pass = (name: string, detail: unknown) => { checks[name] = { status: "passed", detail }; };
  const events: Evidence[] = [];
  const report = { version: 1, seed: 42, status: "failed", checks, errors: [] as { stage: string; message: string }[],
    unverified: [] as string[], changed: [] as string[], failures: [] as Evidence[], rust: [] as RustCheck[] };
  let stage = "contract";
  try {
    const manifest = flags.manifest;
    if (flags.update && (flags.base || flags["compare-only"] || flags.require || flags.full || flags.gaps || flags.previous)) throw Error("Update separately from verification");
    if (flags.approve && !flags.base) throw Error("Approval requires --base");
    if (flags["compare-only"] && (!flags.base || flags.strict || flags.gaps || flags.full)) throw Error("Use --compare-only with --base alone");
    if (flags.base) {
      stage = "baseline";
      const comparison = checkBase(manifest, flags.base, flags.approve);
      checks[stage].detail = comparison;
      if (!comparison.accepted) throw Error("Law manifest weakened " + JSON.stringify(comparison.changes) + "\nReview digest " + comparison.approval);
      pass(stage, comparison);
    }
    if (!flags["compare-only"]) {
      stage = "contract";
      const expected: Contract[] = flags.update ? [] : JSON.parse(read(manifest));
      if (!flags.update) wasm.lawChanges(json(expected), json(expected));
      const tests = flags.test ?? (flags.update
        ? globSync("**/*.oracle.test.{js,ts,mjs,mts}", { exclude: ["**/node_modules/**", "**/target/**", "**/dist/**"] })
        : expected.map(row => row.file));
      const files = [...new Set(tests.map(file => local(process.cwd(), file)))].sort();
      if (!files.length) throw Error("No test files");
      const runTests = (proof = false) => collect(files, events, flags, proof);
      const { completed: first, rust } = runTests();
      const coverage = events.filter(event => event.kind === "conformance");
      if (coverage.length) pass("conformance", coverage.map(({ file, report }) => ({ file, ...report })));
      const actual = first.map(row => row.contract);
      wasm.lawChanges(json(actual), json(actual));
      if (!flags.update && !isDeepStrictEqual(expected, actual)) {
        const changed = JSON.parse(wasm.lawChanges(json(expected), json(actual)));
        checks[stage].detail = { changed, expected: hash(json(expected)), actual: hash(json(actual)) };
        throw Error("Law manifest mismatch " + JSON.stringify(changed) + ". Review changes with --update");
      }
      pass(stage, { laws: actual.map(key), digest: hash(json(actual)), histories: first.reduce((n, row) => n + row.count, 0) });
      if (flags.strict) {
        stage = "determinism";
        const repeat = runTests();
        compareVisits(first, repeat.completed);
        if (!isDeepStrictEqual(rust, repeat.rust)) throw Error("Nondeterministic Rust verification evidence");
        pass(stage, { processes: 2, evaluationsPerHistory: 2 });
      }
      stage = "regressions";
      const cases = globSync("regressions/*.json").sort();
      for (const file of cases) {
        const visit = replay(file, flags.strict);
        if (flags.strict && !isDeepStrictEqual(visit, replay(file, true))) {
          throw Error("Nondeterministic regression " + file);
        }
      }
      if (cases.length) pass(stage, { cases });
      else checks[stage].detail = { cases };
      if (flags.update) writeFileSync(manifest, json(actual));
      if (flags.gaps || flags.full) {
        const owned = [...new Set(actual.flatMap(row => row.owns.map(entry => entry.split("#")[0])))];
        stage = "lint";
        run([cli, "lint", ...files, ...owned], projectEnvironment());
        pass(stage, { files: [...files, ...owned] });
        stage = "mutations";
        pass(stage, checkMutations(cli, files, flags.full));
      }
      if (flags.full || flags.require?.includes("quint")) {
        stage = "quint";
        pass(stage, checkModels(cli, actual));
      }
      let receipts = rust;
      if (flags.full) {
        stage = "anneal";
        const proof = runTests(true);
        if (!isDeepStrictEqual(actual, proof.completed.map(row => row.contract))) throw Error("Law manifest mismatch during proof");
        receipts = proof.rust;
      }
      report.rust = [...receipts.values()].flat()
        .filter((row, i, rows) => rows.findIndex(other => isDeepStrictEqual(row, other)) === i);
      for (const backend of ["anneal", "kani"]) {
        const rows = report.rust.filter(row => row.backend === backend);
        if (rows.length) pass(backend, rows);
      }
    }
    stage = "requirements";
    for (const name of [...(flags.require ?? []), ...(flags.full ? ["anneal"] : [])]) {
      if (!stages.includes(name) || checks[name].status !== "passed") throw Error("Required verification did not run " + name);
    }

    report.status = "passed";
  } catch (error) {
    if (stage === "contract" && events.some(e => e.kind === "nondeterministic")) {
      stage = "determinism";
    }
    const failures = events.filter(event => event.kind === "conformance" && event.report.divergences.length);
    if (failures.length) checks.conformance = { status: "failed", detail: failures };
    if (checks[stage]) checks[stage].status = "failed";
    report.failures = events.filter(event => event.kind === "violation");
    const drift = events.find(e => e.kind === "nondeterministic");
    if (drift) checks.determinism.detail = drift;
    report.errors.push({ stage, message: error instanceof Error ? error.message : String(error) });
    process.exitCode = 1;
  }
  if (flags.previous) {
    try {
      const previous = JSON.parse(read(flags.previous));
      if (previous.version !== 1 || !previous.checks) throw Error("Invalid previous report");
      report.changed = stages.filter(name => !isDeepStrictEqual(previous.checks[name], checks[name]));
    } catch (error) {
      report.status = "failed";
      report.errors.push({ stage: "previous", message: String(error) });
      process.exitCode = 1;
    }
  }
  report.unverified = stages.filter(name => checks[name].status !== "passed");
  if (flags.report) {
    if (resolve(flags.report) === resolve(flags.manifest)) throw Error("The report would overwrite the law manifest");
    mkdirSync(resolve(flags.report, ".."), { recursive: true });
    writeFileSync(flags.report, json(report));
  }
  if (flags.json) console.log(json(report).trim());
  else {
    for (const [name, result] of Object.entries(checks)) {
      if (result.status !== "not_run") console.log(result.status, name, JSON.stringify(result.detail));
    }
    if (flags.previous) console.log("Changed", report.changed.join(", ") || "none");
    if (report.unverified.length) console.log("Unverified", report.unverified.join(", "));
    for (const error of report.errors) console.error(error.message);
  }
}
