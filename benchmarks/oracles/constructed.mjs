import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? import.meta.dirname + "/constructed-results.json");
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
mkdirSync(".generated", { recursive: true });
const file = ".generated/campaign.json";
const jobs = fc.array(fc.integer({ min: 0, max: 9999 }), { minLength: 1, maxLength: 8 });
const engines = ["tanstack", "tenkei"];
const seeds = [1, 42, 20261108];
const results = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  trials: [], fixedOnlyMs: {},
};

function execute(engine, variables, fixedOnly = false) {
  rmSync(file, { force: true });
  const { tests, ms } = run(engine, "campaign.test.mjs", fixedOnly, variables);
  const { old = [], fixed = [] } = JSON.parse(readFileSync(file));
  for (const { history, peak } of old) assert.equal(peak > 1, history.includes(7777));
  for (const { peak } of fixed) assert.equal(peak, 1);
  const paths = tests.filter(t => t.status === "failed").map(t => {
    const message = t.failureMessages[0];
    assert.ok(t.fullName.startsWith("concurrency.old") && message.includes("ORACLE_SEED=" + variables.ORACLE_SEED), message);
    const unit = message.match(/ORACLE_UNIT=['"]random seed: (nested|generated)['"]/)?.[1];
    const path = message.match(/ORACLE_PATH=([0-9:]+)/)?.[1];
    assert.ok(unit && path, message);
    return { unit, path };
  });
  if (engine === "tenkei" && !variables.ORACLE_PATH) {
    for (const entries of [old, fixed]) {
      if (entries[0]?.peak !== 1) continue;
      assert.deepEqual(entries[0], entries[1]);
      entries.splice(1, 1);
    }
  }
  return { ms, old, fixed, paths };
}

function trial(seed, budget, constructed) {
  const runs = constructed ? budget - 10 : budget;
  const variables = {
    ORACLE_SEED: String(seed), JOB_PROFILE: constructed ? "constructed" : "generated", JOB_RUNS: String(runs),
  };
  const generated = fc.sample(jobs, { seed, numRuns: runs });
  const stream = constructed ? [
    ...generated.slice(0, 5).map(h => [0, ...h.slice(0, 7)]),
    ...fc.sample(jobs, { seed: seed + 1, numRuns: 5 }).map(h => [...h.slice(0, 7), 7777]),
    ...generated,
  ] : generated;
  const first = stream.findIndex(h => h.includes(7777));
  const attempts = [];
  const reference = fc.check(fc.property(jobs, h => {
    attempts.push(h);
    return !h.includes(7777);
  }), constructed
    ? { seed, examples: stream.slice(5, 10).map(h => [h]), numRuns: 5 }
    : { seed, numRuns: runs });
  const row = {
    seed, budget, profile: variables.JOB_PROFILE,
    historiesSHA256: createHash("sha256").update(JSON.stringify(stream)).digest("hex"),
  };
  const order = results.trials.length % 2 ? engines.toReversed() : engines;
  for (const engine of order) {
    const { fixed, old, paths } = execute(engine, variables);
    assert.deepEqual(fixed.map(t => t.history), stream);
    const prefix = first < 0 ? budget : first + 1;
    assert.deepEqual(old.slice(0, prefix).map(t => t.history), stream.slice(0, prefix));
    const extra = engine === "tanstack" && constructed && generated.some(h => h.includes(7777));
    assert.equal(paths.length, first < 0 ? 0 : extra ? 2 : 1);
    row[engine] = { firstFailure: first < 0 ? null : prefix, paths };
    if (first < 0) continue;
    const { unit, path } = paths[0];
    assert.equal(unit, constructed ? "nested" : "generated");
    const replay = execute(engine, {
      ...variables, ORACLE_PROPERTY: "concurrency.old", ORACLE_UNIT: "random seed: " + unit, ORACLE_PATH: path,
    });
    assert.deepEqual(replay.paths, [paths[0]]);
    assert.deepEqual(replay.fixed, []);
    assert.equal(path, reference.counterexamplePath);
    const start = constructed ? 5 : 0;
    assert.deepEqual(old.slice(start, start + attempts.length).map(t => t.history), attempts);
    assert.deepEqual(replay.old, [{ history: reference.counterexample[0], peak: 2 }]);
    row[engine].reduced = replay.old[0];
  }
  assert.deepEqual(row.tanstack.paths[0], row.tenkei.paths[0]);
  results.trials.push(row);
  return { variables, stream };
}

for (const budget of [32, 1024]) {
  for (const constructed of [false, true]) {
    const cases = seeds.map(seed => trial(seed, budget, constructed));
    const times = results.fixedOnlyMs[budget + "-" + cases[0].variables.JOB_PROFILE] = { tanstack: [], tenkei: [] };
    for (const [i, { variables, stream }] of [...cases, ...cases].entries()) {
      for (const engine of i % 2 ? engines.toReversed() : engines) {
        const { ms, fixed, old, paths } = execute(engine, variables, true);
        assert.deepEqual(paths, []);
        assert.deepEqual(old, []);
        assert.deepEqual(fixed.map(t => t.history), stream);
        times[engine].push(ms);
      }
    }
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
