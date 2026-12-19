import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { createHash } from "node:crypto";
import fc from "fast-check";
import { run } from "./runner.mjs";
import { scenarios } from "./transfer.mjs";

const roots = process.argv[2] === "--roots";
const sweep = roots || process.argv[2] === "--sweep";
const profile = roots ? "root" : sweep ? "sweep" : "siblings";
const output = resolve(process.argv[sweep ? 3 : 2] ?? join(import.meta.dirname, profile + "-results.json"));
process.chdir(import.meta.dirname);
const read = file => JSON.parse(readFileSync(file, "utf8"));
const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
const report = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: read("package.json").dependencies, trials: [],
};
mkdirSync(".generated", { recursive: true });
const dir = mkdtempSync(resolve(".generated/siblings-"));
const log = join(dir, "effects");
const trace = join(dir, "trace.json");
const events = join(dir, "events.jsonl");

function execute(subject, seed, path, fixed, engine, additional, capture = false) {
  const filter = subject === "qs";
  const id = filter ? "old.filter" : fixed ? "concurrency.fixed" : "concurrency.old";
  const file = filter ? "transfer.test.mjs" : "campaign.test.mjs";
  const cap = engine === "tanstack" && path.includes(":") ? 32 : 1 + additional;
  const candidates = fc.sample(filter ? scenarios.filter.inputs : jobs, { seed, path, numRuns: cap });
  const histories = [];
  let failed = false;
  for (const candidate of candidates) {
    const history = !sweep && filter && candidate.length === 1 && candidate[0] === false ? [true] : candidate;
    histories.push(history);
    failed = !fixed && (filter ? history.includes(false) : history.includes(4) && (sweep || history[1] > 0));
    if (failed) break;
  }
  assert.ok(histories.length);
  writeFileSync(log, "");
  if (capture) writeFileSync(events, "");
  const { tests, ms } = run(engine, file, fixed, {
    ORACLE_SEED: String(seed), ORACLE_PATH: path, ORACLE_PROPERTY: id, ORACLE_UNIT: "random seed: generated",
    TRANSFER_LOG: trace, SIBLING_LOG: log,
    ...(!sweep && { TRANSFER_CHANGE: "single", JOB_REQUIRE_SECOND: "1" }),
    ...(capture && { TENKEI_ORACLE_EVENTS: events }),
    ...(additional && { TENKEI_REPLAY_SIBLINGS: String(additional) }),
  });
  const active = tests.filter(t => t.status !== "skipped");
  assert.equal(active.length, 1);
  const [test] = active;
  assert.equal(test.fullName, id + (engine === "tenkei" ? "" : " random seed: generated"));
  assert.equal(test.status, failed ? "failed" : "passed", test.failureMessages.join("\n"));
  const effects = readFileSync(log, "utf8").trim().split("\n").map(line => JSON.parse(line));
  assert.deepEqual(effects, histories);
  const rows = filter ? read(trace).checks[id] : read(".generated/campaign.json")[fixed ? "fixed" : "old"];
  assert.deepEqual(rows.map(r => r.history), histories);
  const values = rows.map(r => filter ? r.value : r.peak);
  for (const [i, value] of values.entries()) {
    const violation = failed && i === values.length - 1;
    if (filter) assert.deepEqual(value, violation ? { error: "prefix.replace is not a function" } : "a=b");
    else assert.equal(value > 1, violation);
  }
  let failurePath;
  if (failed) {
    const parts = path.split(":").map(Number);
    parts[parts.length - 1] += effects.length - 1;
    const message = test.failureMessages[0];
    failurePath = message.match(/ORACLE_PATH=([0-9:]+)/)?.[1];
    assert.equal(failurePath, parts.join(":"), message);
  }
  const result = { effects, values, failurePath, ms };
  if (roots) {
    assert.ok(Number.isFinite(test.duration));
    result.testMs = test.duration;
  }
  if (capture) {
    const records = readFileSync(events, "utf8").trim().split("\n").map(line => JSON.parse(line));
    const completed = records.filter(r => r.id === id && r.kind === "replay");
    assert.equal(completed.length, failed ? 0 : 1);
    if (!failed) {
      assert.equal(completed[0].replayRuns, effects.length);
      result.nextPath = completed[0].nextPath;
    }
  }
  return result;
}

function compareSavedPaths() {
  const queues = read("results.json").campaigns;
  const filters = read("transfer-results.json").cases;
  for (const { seed, path } of queues) {
    for (const subject of ["qs", "p-queue"]) {
      const selected = subject === "qs" ? filters[seed].filter.path : path;
      for (const fixed of [false, true]) {
        const trial = { seed, subject, fixed, path: selected };
        for (const [label, count] of [["exact", 0], ["one", 1]]) {
          trial[label] = execute(subject, seed, selected, fixed, "tenkei", count);
        }
        for (const order of [["tanstack", "tenkei"], ["tenkei", "tanstack"]]) {
          for (const engine of order) {
            const { ms, ...result } = execute(subject, seed, selected, fixed, engine, engine === "tenkei" ? 31 : 0);
            trial.matched ??= result;
            assert.deepEqual(result, trial.matched);
            (trial[engine] ??= []).push(ms);
          }
        }
        if (trial.matched.failurePath) {
          const single = execute(subject, seed, trial.matched.failurePath, fixed, "tenkei", 0);
          assert.deepEqual(single.effects, trial.matched.effects.slice(-1));
          assert.equal(single.failurePath, trial.matched.failurePath);
        }
        report.trials.push(trial);
      }
      console.log(seed, subject, "verified");
    }
  }
}

function comparePair(subject, seed, path, fixed, additional) {
  const order = seed % 2 ? ["tanstack", "tenkei"] : ["tenkei", "tanstack"];
  const results = {};
  for (const engine of order) {
    results[engine] = execute(subject, seed, path, fixed, engine, engine === "tenkei" ? additional : 0);
  }
  const { ms: tanstack, testMs: tanstackTest, ...matched } = results.tanstack;
  const { ms: tenkei, testMs: tenkeiTest, ...actual } = results.tenkei;
  assert.deepEqual(actual, matched);
  return { matched, tanstack, tenkei, tanstackTest, tenkeiTest };
}

function compareRoots(subject, seed, fixed, rootIndex) {
  for (const path of new Set(["0", String(rootIndex)])) {
    const { matched, ...timings } = comparePair(subject, seed, path, fixed, 0);
    assert.equal(matched.effects.length, 1);
    if (path === String(rootIndex)) assert.equal(matched.failurePath, fixed ? undefined : path);
    report.trials.push({ subject, seed, fixed, path, rootIndex, ...matched, ...timings });
  }
}

function compareBudgets() {
  for (let seed = 1; seed <= 20; seed++) {
    for (const subject of ["qs", "p-queue"]) {
      const filter = subject === "qs";
      const arbitrary = filter ? scenarios.filter.inputs : jobs;
      const root = fc.check(fc.property(arbitrary, h => !h.includes(filter ? false : 4)), { seed, numRuns: 32 });
      assert.ok(root.failed);
      const path = (root.numRuns - 1) + ":0";
      for (const fixed of [false, true]) {
        if (roots) {
          compareRoots(subject, seed, fixed, root.numRuns - 1);
          continue;
        }
        const { matched, tanstack, tenkei } = comparePair(subject, seed, path, fixed, 31);
        const { effects, values, failurePath } = matched;
        const five = execute(subject, seed, path, fixed, "tenkei", 4);
        assert.deepEqual(five.effects, effects.slice(0, 5));
        assert.deepEqual(five.values, values.slice(0, 5));
        assert.equal(five.failurePath, effects.length <= 5 ? failurePath : undefined);
        const first = execute(subject, seed, path, fixed, "tenkei", 1, true);
        const nextPath = first.nextPath;
        assert.equal(nextPath, effects.length > 2 ? (root.numRuns - 1) + ":2" : undefined);
        const parts = [first];
        if (nextPath) parts.push(execute(subject, seed, nextPath, fixed, "tenkei", 29, true));
        assert.deepEqual(parts.flatMap(t => t.effects), effects);
        assert.deepEqual(parts.flatMap(t => t.values), values);
        assert.equal(parts.at(-1).failurePath, failurePath);
        report.trials.push({
          subject, seed, fixed, path, writes: effects.length, failurePath, nextPath,
          tanstack, tenkei, fiveMs: five.ms, splitMs: parts.map(t => t.ms),
          digest: createHash("sha256").update(JSON.stringify(matched)).digest("hex"),
        });
      }
    }
    console.log("verified seed", seed);
  }
  if (roots) return;
  report.budgets = [1, 2, 3, 4, 5, 32].map(limit => {
    const rows = report.trials;
    const writes = fixed => rows.filter(t => t.fixed === fixed).reduce((sum, t) => sum + Math.min(limit, t.writes), 0);
    const detected = subject => rows.filter(t => !t.fixed && t.subject === subject && t.failurePath && t.writes <= limit).length;
    return { limit, qs: detected("qs"), queue: detected("p-queue"), oldWrites: writes(false), fixedWrites: writes(true) };
  });
}

try {
  if (sweep) compareBudgets();
  else compareSavedPaths();
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
