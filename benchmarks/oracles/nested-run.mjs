import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "nested-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/requests.json");
const engines = ["tanstack", "tenkei"];
if (process.argv[3] === "--baseline") engines.push("baseline");
const { dayold, dayfixed, "@tanstack/oracles": tanstack, "fast-check": fastCheck, vitest } =
  JSON.parse(readFileSync("package.json")).dependencies;
const report = {
  node: process.version, platform: process.platform, arch: process.arch, dayold, dayfixed, tanstack, fastCheck, vitest,
  trials: [], timings: [],
};

function measure(engine, id, fixed, shape, mode, size) {
  rmSync(log, { force: true });
  const { tests, ms } = run(engine, "nested.test.mjs", fixed, {
    ORACLE_PROPERTY: id, ORACLE_SEED: "42", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated",
    REQUEST_SHAPE: shape, REQUEST_COPY: mode, REQUEST_COUNT: String(size), REQUEST_LOG: log,
  });
  const active = tests.filter(t => t.status !== "skipped");
  assert.equal(active.length, 1);
  const [test] = active;
  assert.equal(test.fullName, engine === "tanstack" ? id + " random seed: generated" : id);
  const { calls, checks, converted, modeled, input, modelInput, actual, expected, suiteMs } = JSON.parse(readFileSync(log));
  assert.deepEqual([calls, checks, converted, modeled], [1, 1, size, size]);
  const months = id === "months";
  assert.equal(size % 3, 0);
  const correct = (months ? 2628000000 : 60000) * size;
  const observed = fixed ? correct : months ? 2592000000 * size : "NaN";
  const shared = engine === "tanstack" && mode === "slice";
  assert.equal(actual, observed);
  assert.equal(expected, shared ? observed : correct);
  const failed = !fixed && !shared;
  assert.equal(test.status, failed ? "failed" : "passed", test.failureMessages.join("\n"));
  if (failed) assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
  if (size === 3) {
    const wrap = duration => shape === "records" ? duration : { duration };
    assert.deepEqual(input, [0, 1, 2].map(amount => wrap({ amount, unit: months ? "months" : "minutes" })));
    const rewritten = [0, 1, 2].map(i => wrap({ amount: observed === "NaN" ? "NaN" : i * observed / 3, unit: "ms" }));
    assert.deepEqual(modelInput, shared ? rewritten : input);
    report.trials.push({ engine, id, fixed, shape, mode, actual, expected, status: test.status });
  } else {
    report.timings.push({ engine, shape, size, ms, suiteMs, actual, expected });
  }
}

for (const id of ["months", "partial"]) {
  for (const fixed of [false, true]) {
    for (const shape of ["records", "nested"]) {
      for (const mode of ["readonly", "slice", "deep"]) {
        for (const engine of engines) measure(engine, id, fixed, shape, mode, 3);
      }
    }
  }
  console.log(id, "verified");
}

for (let i = 0; i < 6; i++) {
  const offset = Math.floor(i / 2) % engines.length;
  const order = [...engines.slice(offset), ...engines.slice(0, offset)];
  if (i % 2) order.reverse();
  for (const shape of ["numbers", "records", "nested"]) {
    for (const engine of order) measure(engine, "months", true, shape, "readonly", 16383);
  }
  console.log("timing round", i + 1);
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
