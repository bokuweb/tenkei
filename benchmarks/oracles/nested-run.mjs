import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { parseArgs } from "node:util";
import { replacementCount } from "./replacement-count.mjs";
import { run } from "./runner.mjs";

const { values, positionals } = parseArgs({
  options: {
    batch: { type: "boolean" }, aliases: { type: "boolean" }, "nested-aliases": { type: "boolean" },
    "child-aliases": { type: "boolean" }, "multi-child": { type: "boolean" },
    external: { type: "boolean" }, sustained: { type: "boolean" }, "checks-only": { type: "boolean" },
    intermittent: { type: "boolean" }, swap: { type: "boolean" }, "replace-count": { type: "string" }, replace: { type: "boolean" }, fresh: { type: "boolean" }, sizes: { type: "boolean" }, baseline: { type: "boolean" }, thread: { type: "boolean" },
  },
  allowPositionals: true,
});
if (positionals.length > 1) throw new Error("Expected one output path");
const { batch, external, sizes, sustained } = values;
const multi = values["multi-child"];
const childAliases = multi || values["child-aliases"];
const nestedAliases = childAliases || values["nested-aliases"];
const aliases = batch || nestedAliases || values.aliases;
if (external && (aliases || sustained)) throw new Error("--external needs the flat and nested request fixtures");
if (sizes && (aliases || external || values["checks-only"])) throw new Error("--sizes needs readonly timings");
const replace = replacementCount(values);
const { swap, intermittent } = values;
if ([swap, intermittent, values.fresh, replace].filter(Boolean).length > 1) {
  throw new Error("Choose one of --swap, --intermittent, --fresh or --replace");
}
if ((values.fresh || replace || swap || intermittent) && (!sustained || aliases || values["checks-only"])) throw new Error("Input changes require --sustained without aliases");
const fixture = batch ? "reader" : aliases ? "alias" : "nested";
const prefix = multi ? "nested-child-multi-" : childAliases ? "nested-child-" : nestedAliases ? "nested-" : "";
const name = sizes ? (sustained ? "sizes-sustained" : "sizes") : external ? "external" : sustained ? "sustained" : prefix + fixture;
const variant = intermittent ? "-intermittent" : swap ? "-swap" : values.fresh ? "-fresh" : replace === 1 ? "-replace" : replace ? "-replace-" + replace : "";
const output = resolve(positionals[0] ?? resolve(import.meta.dirname, name + variant + "-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/requests.json");
const engines = ["tanstack", "tenkei"];
if (values.baseline) engines.push("baseline");
const { dayold, dayfixed, "@tanstack/oracles": tanstack, "fast-check": fastCheck, vitest } =
  JSON.parse(readFileSync("package.json")).dependencies;
const report = {
  node: process.version, platform: process.platform, arch: process.arch, dayold, dayfixed, tanstack, fastCheck, vitest,
  trials: [], timings: [],
};

function measure(engine, id, fixed, shape, mode, size) {
  rmSync(log, { force: true });
  const thread = values.thread && size > 3;
  const runs = (batch || sustained) && size > 3 ? 32 : 1;
  const { tests, ms } = run(engine, "nested.test.mjs", fixed, {
    REQUEST_INTERMITTENT: intermittent && size > 3 ? "1" : "0",
    REQUEST_SWAP: swap && size > 3 ? "1" : "0",
    REQUEST_REPLACE: String(size > 3 ? replace : 0),
    REQUEST_FRESH: values.fresh && size > 3 ? "1" : "0",
    REQUEST_THREAD_TIME: thread ? "1" : "0",
    REQUEST_ID: id, ORACLE_SEED: "42", REQUEST_RUNS: String(runs),
    ...(runs === 1 && { ORACLE_PROPERTY: id, ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated" }),
    REQUEST_SHAPE: shape, REQUEST_COPY: mode, REQUEST_COUNT: String(size), REQUEST_LOG: log,
  });
  const active = tests.filter(t => t.status !== "skipped");
  const extra = runs > 1 && engine === "tanstack" ? 3 : 0;
  assert.deepEqual(active.slice(1).map(t => [t.fullName, t.status]),
    Array.from({ length: extra }, (_, i) => [id + " determinism: generated " + i, "passed"]));
  const [test] = active;
  assert.equal(test.fullName, engine === "tanstack" ? id + " random seed: generated" : id);
  const { calls, checks, replacements, swaps, sharedChecks, generated, converted, modeled, received, checked, input, modelInput, sourceAmount, actual, expected, suiteMs, threadMs } =
    JSON.parse(readFileSync(log));
  const months = id === "months";
  assert.equal(size % 3, 0);
  const unique = shape.endsWith("shared") ? size / 3 * 2 : size;
  const processed = mode === "split" ? size : mode === "merge" ? 1 : unique;
  const judgments = runs + Number(runs > 1 && engine !== "tanstack");
  const executions = judgments + 2 * extra;
  assert.deepEqual([calls, checks, converted, modeled], [executions, judgments, processed * executions, unique * judgments]);
  if (aliases) assert.deepEqual([received, checked], [unique * executions, unique * judgments]);
  const rate = months ? 2628000000 : 60000;
  const correct = rate * unique;
  const observed = fixed ? rate * processed : months ? 2592000000 * processed : "NaN";
  const shared = engine === "tanstack" && mode === "slice";
  assert.equal(actual, observed);
  const changed = engine === "tanstack" && mode === "external";
  if (mode === "external") assert.equal(sourceAmount, 1);
  assert.equal(expected, shared ? observed : changed ? correct + rate : correct);
  const failed = observed !== expected;
  assert.equal(test.status, failed ? "failed" : "passed", test.failureMessages.join("\n"));
  if (failed) assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
  if (size === 3) {
    const wrap = duration => multi ? { original: { amount: 1, unit: months ? "months" : "minutes" }, duration }
      : shape.startsWith("nested") ? { duration } : duration;
    const amounts = aliases ? [1, 1, 1] : [0, 1, 2];
    assert.deepEqual(input, amounts.map(amount => wrap({ amount, unit: months ? "months" : "minutes" })));
    const rewritten = amounts.map(i => wrap({ amount: observed === "NaN" ? "NaN" : i * observed / processed, unit: "ms" }));
    if (changed) assert.deepEqual(modelInput, [input[1], input[1], input[2]]);
    else assert.deepEqual(modelInput, shared ? rewritten : input);
    report.trials.push({ engine, id, fixed, shape, mode, ...(aliases && { received, converted, modeled, checked }), ...(external && { sourceAmount, correct }), actual, expected, status: test.status });
  } else {
    if (thread) assert.ok(threadMs > 0);
    if (intermittent) assert.equal(sharedChecks, Math.floor(checks / 3));
    if (swap) assert.equal(swaps, checks);
    if (replace) assert.equal(replacements, checks * replace);
    if (values.fresh) assert.ok(generated >= runs);
    report.timings.push({ engine, shape, size, replacements, swaps, sharedChecks, ...(values.fresh && { fresh: true, generated }), ...(runs > 1 && { runs, calls, converted, modeled, checks }), ms, suiteMs, threadMs, actual, expected });
  }
}

const identityShapes = [prefix + "shared", prefix + "distinct"];
for (const id of ["months", "partial"]) {
  for (const fixed of [false, true]) {
    for (const shape of aliases ? [identityShapes[0]] : ["records", "nested"]) {
      const modes = external ? ["readonly", "external"] : ["readonly", "slice", "deep"];
      if (aliases && fixed) modes.push("split");
      if ((batch || nestedAliases) && fixed) modes.push("merge");
      for (const mode of modes) {
        for (const engine of engines) measure(engine, id, fixed, shape, mode, 3);
      }
    }
  }
  console.log(id, "verified");
}

const shapes = aliases ? identityShapes : sustained || sizes ? ["records", "nested"] : ["numbers", "records", "nested"];
const rounds = external || values["checks-only"] ? 0 : 6;
for (let i = 0; i < rounds; i++) {
  const offset = Math.floor(i / 2) % engines.length;
  const order = [...engines.slice(offset), ...engines.slice(0, offset)];
  if (i % 2) order.reverse();
  for (const size of sizes ? [255, 2046, 16383] : [16383]) for (const shape of shapes) {
    for (const engine of order) measure(engine, "months", true, shape, "readonly", size);
  }
  console.log("timing round", i + 1);
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
