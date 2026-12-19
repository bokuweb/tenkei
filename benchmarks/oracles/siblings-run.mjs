import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";
import { scenarios } from "./transfer.mjs";

const output = resolve(process.argv[2] ?? join(import.meta.dirname, "siblings-results.json"));
process.chdir(import.meta.dirname);
const read = file => JSON.parse(readFileSync(file, "utf8"));
const queues = read("results.json").campaigns;
const filters = read("transfer-results.json").cases;
const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
const report = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: read("package.json").dependencies, trials: [],
};
mkdirSync(".generated", { recursive: true });
const dir = mkdtempSync(resolve(".generated/siblings-"));
const log = join(dir, "effects");
const trace = join(dir, "trace.json");

function execute(subject, seed, path, fixed, engine, additional) {
  const filter = subject === "qs";
  const id = filter ? "old.filter" : fixed ? "concurrency.fixed" : "concurrency.old";
  const file = filter ? "transfer.test.mjs" : "campaign.test.mjs";
  const cap = engine === "tanstack" ? 32 : 1 + additional;
  const candidates = fc.sample(filter ? scenarios.filter.inputs : jobs, { seed, path, numRuns: cap });
  const histories = [];
  let failed = false;
  for (const candidate of candidates) {
    const history = filter && candidate.length === 1 && candidate[0] === false ? [true] : candidate;
    histories.push(history);
    failed = !fixed && (filter ? history.includes(false) : history.includes(4) && history[1] > 0);
    if (failed) break;
  }
  assert.ok(histories.length);
  writeFileSync(log, "");
  const { tests, ms } = run(engine, file, fixed, {
    ORACLE_SEED: String(seed), ORACLE_PATH: path, ORACLE_PROPERTY: id, ORACLE_UNIT: "random seed: generated",
    TRANSFER_CHANGE: "single", TRANSFER_LOG: trace, JOB_REQUIRE_SECOND: "1", SIBLING_LOG: log,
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
  return { effects, values, failurePath, ms };
}

try {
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
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
