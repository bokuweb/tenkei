import { startup } from "./startup.mjs";
import { campaigns } from "./campaigns.mjs";
import { asyncCompatibility } from "./async-compat.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { cases, generated, inputs, seed, observe, subjects } from "./subjects.mjs";

const reportPath = process.argv[2] ? resolve(process.argv[2]) : resolve(import.meta.dirname, "results.json");
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
const revision = "8b8a3d1ee4dcfffcc331069c9d2026e39d054902";
const url = "https://raw.githubusercontent.com/TanStack/oracles/" + revision + "/packages/oracles/tests/config.test.ts";
const source = execFileSync("curl", ["-fsSL", "--retry", "3", url], { encoding: "utf8" });
assert.equal(createHash("sha256").update(source).digest("hex"), "2b8f87909b2b26ae1cff10ee7d5d357def78cd3ff47f08b90392e0e16ef4728d");
mkdirSync(".generated", { recursive: true });
const engines = ["tanstack", "tenkei"];
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(ORACLE_|ACME_ORACLE_|OTHER_ORACLE_)/.test(key)));

function run(engine, file, fixedOnly = false, variables = {}) {
  const report = ".generated/report.json";
  rmSync(report, { force: true });
  const start = performance.now();
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", file,
    "--reporter=json", "--outputFile=" + report], {
    env: {
      ...env, ENGINE: engine, FIXED_ONLY: fixedOnly ? "1" : "0",
      MEASURE_PACKAGE: file.endsWith(".test.mjs") ? "1" : "0",
      ...(file.includes("config.test") ? {} : { ORACLE_SEED: String(seed) }), ...variables,
    }, encoding: "utf8", timeout: 30_000,
  });
  const ms = Math.round(performance.now() - start);
  assert.ok([0, 1].includes(child.status), child.error?.message ?? child.stderr);
  const result = JSON.parse(readFileSync(report));
  assert.equal(result.testResults.length, 1);
  const tests = result.testResults[0].assertionResults;
  assert.ok(tests.length && tests.every(t => ["passed", "failed"].includes(t.status) || (variables.ORACLE_PATH && t.status === "skipped")));
  assert.equal(child.status, Number(tests.some(t => t.status === "failed")));
  return { tests, ms };
}

const results = { revision, node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies, seed, inputs, config: {}, observations: {}, trials: {} };
for (const engine of engines) {
  const upstream = resolve("node_modules/@tanstack/oracles/dist/esm");
  const index = engine === "tenkei" ? resolve("../../npm/dist/npm/oracles.js") : upstream + "/index.js";
  const witness = engine === "tenkei" ? index : upstream + "/oracle-replay-witness.js";
  const file = ".generated/config.test.ts";
  writeFileSync(file, source.replaceAll("../src/index", index).replaceAll("../src/oracle-replay-witness", witness));
  const { tests } = run(engine, file);
  assert.equal(tests.length, 17);
  results.config[engine] = { total: tests.length, passed: tests.filter(t => t.status === "passed").length,
    failed: tests.filter(t => t.status === "failed").map(t => t.title) };
  results.trials[engine] = [];
}

results.startup = startup();
results.campaigns = campaigns(run);
results.controls = asyncCompatibility(run, revision);
results.edges = {};
for (const engine of engines) {
  const { tests } = run(engine, "scheduler-edge.test.mjs");
  assert.equal(tests.length, 3);
  results.edges[engine] = tests.map(t => ({ name: t.title, status: t.status }));
}

const observations = {};
const relevant = new Set();
for (const [name, example] of Object.entries({ ...cases, ...generated })) {
  const old = await observe(example, subjects.old);
  const fixed = await observe(example, subjects.fixed);
  assert.deepEqual(fixed, example.expected);
  if (name in cases && name !== "rounded") assert.notDeepEqual(old, fixed);
  if (name === "rounded") assert.equal(old, fixed);
  if (old !== fixed) relevant.add(name);
  observations["old." + name] = Number.isNaN(old) ? "NaN" : old;
  observations["fixed." + name] = fixed;
  if (name in cases) results.observations[name] = { old: observations["old." + name], fixed };
}

function trial(engine, fixedOnly) {
  const work = ".generated/work.json";
  rmSync(work, { force: true });
  const { tests, ms } = run(engine, "regressions.test.mjs", fixedOnly);
  const { observations: seen, checks, ...metrics } = JSON.parse(readFileSync(work));
  const ids = Object.keys(observations).sort();
  assert.deepEqual(Object.keys(seen).sort(), ids);
  assert.deepEqual(Object.keys(checks).sort(), ids);
  for (const id of ids) {
    assert.deepEqual(seen[id], observations[fixedOnly ? id.replace(/^old\./, "fixed.") : id]);
  }
  metrics.checks = Object.values(checks).reduce((total, count) => total + count, 0);
  assert.ok(metrics.drivers >= metrics.checks);
  assert.equal(tests.length, ids.length * (engine === "tanstack" ? 2 : 1));
  const detected = [];
  for (const id of ids) {
    const group = tests.filter(t => t.fullName === id || t.fullName.startsWith(id + " "));
    const main = group.filter(t => !t.fullName.endsWith(" determinism"));
    assert.equal(main.length, 1, id);
    if (main[0].status === "passed") continue;
    const message = main[0].failureMessages[0];
    assert.ok(message.includes("OracleViolation") && message.includes("REGRESSION_" + id), message);
    assert.ok(!fixedOnly && id.startsWith("old."), "false positive " + id);
    detected.push(id.slice(4));
  }
  assert.equal(detected.length, tests.filter(t => t.status === "failed").length);
  return { ms, ...metrics, detected };
}

results.trials.core = [];
results.fixedOnly = { tanstack: [], tenkei: [], core: [] };
const entries = [...engines, "core"];
const orders = entries.map((_, i) => [...entries.slice(i), ...entries.slice(0, i)]);
orders.push(...orders.map(order => [...order].reverse()));
for (const [n, order] of orders.entries()) {
  for (const fixedOnly of n % 2 ? [true, false] : [false, true]) {
    const runs = fixedOnly ? results.fixedOnly : results.trials;
    for (const engine of order) {
      const sample = trial(engine, fixedOnly);
      if (runs[engine].length) assert.deepEqual(sample.detected, runs[engine][0].detected);
      runs[engine].push(sample);
    }
  }
}
assert.deepEqual(results.trials.core[0].detected, results.trials.tenkei[0].detected);
results.outcomes = {};
for (const [suite, examples] of Object.entries({ known: cases, generated })) {
  const buckets = { both: [], tenkei: [], tanstack: [], neither: [] };
  for (const name of Object.keys(examples)) {
    const hits = engines.filter(engine => results.trials[engine][0].detected.includes(name));
    if (suite === "generated" && !relevant.has(name)) {
      assert.deepEqual(hits, [], "false positive " + name);
      continue;
    }
    buckets[hits.length === 2 ? "both" : hits[0] ?? "neither"].push(name);
  }
  results.outcomes[suite] = buckets;
}
for (const [name, runs] of Object.entries({ trials: results.trials, fixedOnly: results.fixedOnly })) {
  for (const engine of entries) {
    runs[engine] = runs[engine].map(({ detected, ...metrics }) => metrics);
    for (const field of ["ms", "importMs", "suiteMs"]) {
      const times = runs[engine].map(t => t[field]).sort((a, b) => a - b);
      console.log(name, engine, field, [times[0], (times[2] + times[3]) / 2, times[5]].map(t => t.toFixed(1)));
    }
  }
}
mkdirSync(dirname(reportPath), { recursive: true });
writeFileSync(reportPath, JSON.stringify(results, null, 2) + "\n");
assert.deepEqual(results.outcomes.known.both, Object.keys(cases).filter(name => name !== "rounded"));
assert.deepEqual(results.outcomes.known.neither, ["rounded"]);
assert.equal(results.outcomes.generated.both.length, 47);
assert.equal(results.config.tanstack.passed, 17);
assert.equal(results.config.tenkei.passed, 17);
for (const engine of engines) {
  for (const suite of Object.values(results.controls)) assert.equal(suite[engine].passed, suite[engine].total);
  assert.ok(results.edges[engine].every(t => t.status === "passed"));
}
