import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, rmSync } from "node:fs";
import fc from "fast-check";

const engines = ["tanstack", "tenkei"];
const file = ".generated/campaign.json";

function execute(run, engine, seed, path) {
  const variables = { ORACLE_SEED: String(seed) };
  if (path) Object.assign(variables, {
    ORACLE_PROPERTY: "concurrency.old", ORACLE_UNIT: "random seed: generated", ORACLE_PATH: path,
  });
  rmSync(file, { force: true });
  const { tests } = run(engine, "campaign.test.mjs", false, variables);
  const failed = tests.filter(t => t.status === "failed");
  assert.equal(failed.length, 1, JSON.stringify(tests.map(t => t.fullName)));
  assert.equal(failed[0].fullName, engine === "tenkei" ? "concurrency.old" : "concurrency.old random seed: generated");
  const message = failed[0].failureMessages[0];
  const recorded = message.match(/ORACLE_PATH=([0-9:]+)/)?.[1];
  assert.ok(recorded && message.includes("ORACLE_SEED=" + seed), message);
  const { old, fixed } = JSON.parse(readFileSync(file));
  for (const { history, peak } of old) assert.equal(peak > 1, history.includes(4));
  for (const { peak } of fixed) assert.equal(peak, 1);
  if (path) {
    assert.equal(recorded, path);
    assert.equal(old.length, 1);
    assert.equal(fixed.length, 0);
  } else {
    assert.ok(tests.some(t => t.fullName.startsWith("concurrency.fixed") && t.status === "passed"));
    if (engine === "tenkei") {
      assert.deepEqual(fixed[0], fixed[1]);
      fixed.splice(1, 1);
      if (old[0].peak === 1) {
        assert.deepEqual(old[0], old[1]);
        old.splice(1, 1);
      }
    }
  }
  return { path: recorded, old, fixed };
}

export function campaigns(run) {
  return [1, 42, 20261108].map(seed => {
    const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
    const params = { seed, numRuns: 32 };
    const stream = fc.sample(jobs, params);
    const reference = fc.check(fc.property(jobs, history => !history.includes(4)), params);
    const first = stream.findIndex(history => history.includes(4));
    assert.ok(first >= 0);
    const results = engines.map(engine => {
      const { old, fixed, path } = execute(run, engine, seed);
      assert.deepEqual(fixed.map(t => t.history), stream);
      assert.deepEqual(old.slice(0, first + 1).map(t => t.history), stream.slice(0, first + 1));
      const reduced = execute(run, engine, seed, path).old[0];
      assert.equal(path, reference.counterexamplePath);
      assert.deepEqual(reduced.history, reference.counterexample[0]);
      assert.ok(reduced.peak > 1);
      assert.deepEqual(reduced, old.findLast(t => t.peak > 1));
      return { path, old, reduced };
    });
    assert.deepEqual(results[0], results[1]);
    const { path, old, reduced } = results[0];
    return {
      seed, runs: stream.length, firstFailure: first + 1, path, original: old[first], reduced,
      shrinkAttempts: old.length - first - 1,
      historiesSHA256: createHash("sha256").update(JSON.stringify({ stream, old })).digest("hex"),
    };
  });
}
