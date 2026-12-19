import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";
import { scenarios } from "./transfer.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "batch-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/batch.json");
const report = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  trials: [],
};
const roots = JSON.parse(readFileSync("root-results.json")).trials.filter(t => t.path === "0");
const cases = Object.fromEntries(roots.map(t => [
  [t.subject === "qs" ? "qs" : "queue", t.seed, t.fixed ? "fixed" : "old"].join("."),
  { effects: t.effects, values: t.values, failed: t.failurePath !== undefined },
]));
assert.equal(Object.keys(cases).length, 80);
const stream = {
  stream: { effects: fc.sample(scenarios.filter.inputs, { seed: 0, numRuns: 16384 }), values: Array(16384).fill("a=b"), failed: false },
};

function measure(engine, profile) {
  const fixed = profile === "stream";
  const local = engine !== "tanstack";
  const expected = fixed ? stream : cases;
  rmSync(log, { force: true });
  const { ms, tests } = run(engine, "batch.test.mjs", fixed, { ORACLE_SEED: "0", BATCH_LOG: log });
  const { importMs, suiteMs, results } = JSON.parse(readFileSync(log));
  assert.deepEqual(Object.keys(results), Object.keys(expected));
  assert.equal(tests.length, Object.keys(expected).length * (local ? 1 : 4));
  const failed = [];
  let drivers = 0, checks = 0;
  for (const [id, row] of Object.entries(expected)) {
    const name = local ? id : id + " random seed: generated";
    const test = tests.find(t => t.fullName === name);
    assert.equal(test.status, row.failed ? "failed" : "passed", test.failureMessages.join("\n"));
    if (row.failed) {
      assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
      failed.push(id);
    }
    const { effects, values } = results[id];
    drivers += effects.length;
    checks += values.length;
    if (local && !row.failed) {
      assert.deepEqual(effects.splice(1, 1), [row.effects[0]]);
      assert.deepEqual(values.splice(1, 1), [row.values[0]]);
    } else if (!local) {
      const repeats = fixed ? row.effects.slice(0, 3) : Array(3).fill(row.effects[0]);
      assert.deepEqual(effects.splice(row.effects.length), repeats.flatMap(h => [h, h]));
    }
    assert.deepEqual(effects, row.effects);
    assert.deepEqual(values, row.values);
  }
  assert.equal(tests.filter(t => t.status === "failed").length, failed.length);
  const digest = createHash("sha256").update(JSON.stringify(results)).digest("hex");
  report[profile] ??= { failed, digest };
  assert.deepEqual({ failed, digest }, report[profile]);
  report.trials.push({ engine, profile, drivers, checks, ms, importMs, suiteMs });
}

const engines = ["tanstack", "tenkei"];
if (process.argv[3] === "--baseline") engines.push("baseline");
for (let i = 0; i < 8; i++) {
  for (const profile of ["cases", "stream"]) {
    for (const engine of i % 2 ? engines.toReversed() : engines) measure(engine, profile);
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
