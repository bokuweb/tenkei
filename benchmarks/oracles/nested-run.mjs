import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { run } from "./runner.mjs";

const aliases = process.argv[2] === "--aliases";
const output = resolve(process.argv[aliases ? 3 : 2] ?? resolve(import.meta.dirname, aliases ? "alias-results.json" : "nested-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/requests.json");
const engines = ["tanstack", "tenkei"];
if (process.argv[aliases ? 4 : 3] === "--baseline") engines.push("baseline");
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
  const { calls, checks, converted, modeled, received, checked, input, modelInput, actual, expected, suiteMs } =
    JSON.parse(readFileSync(log));
  const months = id === "months";
  assert.equal(size % 3, 0);
  const unique = shape === "shared" ? size / 3 * 2 : size;
  const processed = mode === "split" ? size : unique;
  assert.deepEqual([calls, checks, converted, modeled], [1, 1, processed, unique]);
  if (aliases) assert.deepEqual([received, checked], [unique, unique]);
  const rate = months ? 2628000000 : 60000;
  const correct = rate * unique;
  const observed = fixed ? rate * processed : months ? 2592000000 * processed : "NaN";
  const shared = engine === "tanstack" && mode === "slice";
  assert.equal(actual, observed);
  assert.equal(expected, shared ? observed : correct);
  const failed = !shared && observed !== correct;
  assert.equal(test.status, failed ? "failed" : "passed", test.failureMessages.join("\n"));
  if (failed) assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
  if (size === 3) {
    const wrap = duration => shape === "nested" ? { duration } : duration;
    const amounts = aliases ? [1, 1, 1] : [0, 1, 2];
    assert.deepEqual(input, amounts.map(amount => wrap({ amount, unit: months ? "months" : "minutes" })));
    const rewritten = amounts.map(i => wrap({ amount: observed === "NaN" ? "NaN" : i * observed / processed, unit: "ms" }));
    assert.deepEqual(modelInput, shared ? rewritten : input);
    report.trials.push({ engine, id, fixed, shape, mode, ...(aliases && { received, converted, modeled, checked }), actual, expected, status: test.status });
  } else {
    report.timings.push({ engine, shape, size, ms, suiteMs, actual, expected });
  }
}

for (const id of ["months", "partial"]) {
  for (const fixed of [false, true]) {
    for (const shape of aliases ? ["shared"] : ["records", "nested"]) {
      const modes = ["readonly", "slice", "deep"];
      if (aliases && fixed) modes.push("split");
      for (const mode of modes) {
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
  for (const shape of aliases ? ["shared", "distinct"] : ["numbers", "records", "nested"]) {
    for (const engine of order) measure(engine, "months", true, shape, "readonly", 16383);
  }
  console.log("timing round", i + 1);
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
