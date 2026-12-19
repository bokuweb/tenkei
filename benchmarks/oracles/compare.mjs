import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { cases, generated, inputs, seed, observe, subjects } from "./subjects.mjs";

process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
const revision = "8b8a3d1ee4dcfffcc331069c9d2026e39d054902";
const url = "https://raw.githubusercontent.com/TanStack/oracles/" + revision + "/packages/oracles/tests/config.test.ts";
const source = execFileSync("curl", ["-fsSL", "--retry", "3", url], { encoding: "utf8" });
assert.equal(createHash("sha256").update(source).digest("hex"), "2b8f87909b2b26ae1cff10ee7d5d357def78cd3ff47f08b90392e0e16ef4728d");
mkdirSync(".generated", { recursive: true });
const engines = ["tanstack", "tenkei"];
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(ORACLE_|ACME_ORACLE_|OTHER_ORACLE_)/.test(key)));

function run(engine, file) {
  const report = ".generated/report.json";
  rmSync(report, { force: true });
  const start = performance.now();
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", file,
    "--reporter=json", "--outputFile=" + report], {
    env: { ...env, ENGINE: engine }, encoding: "utf8", timeout: 30_000,
  });
  const ms = Math.round(performance.now() - start);
  assert.ok([0, 1].includes(child.status), child.error?.message ?? child.stderr);
  const result = JSON.parse(readFileSync(report));
  assert.equal(result.testResults.length, 1);
  const tests = result.testResults[0].assertionResults;
  assert.ok(tests.length && tests.every(t => ["passed", "failed"].includes(t.status)));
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

for (const [name, example] of Object.entries(cases)) {
  const old = observe(example, subjects.old);
  const fixed = observe(example, subjects.fixed);
  assert.deepEqual(fixed, example.expected);
  if (name !== "rounded") assert.notDeepEqual(old, fixed);
  results.observations[name] = { old: Number.isNaN(old) ? "NaN" : old, fixed };
}

for (let n = 0; n < 6; n++) {
  for (const engine of n % 2 ? [...engines].reverse() : engines) {
    const { tests, ms } = run(engine, "regressions.test.mjs");
    const detected = new Set();
    for (const version of Object.keys(subjects)) {
      for (const name of Object.keys({ ...cases, ...generated })) {
        const id = version + "." + name;
        const group = tests.filter(t => t.fullName === id || t.fullName.startsWith(id + " "));
        assert.ok(group.some(t => !t.fullName.endsWith(" determinism")), id);
        for (const t of group.filter(t => t.status === "failed")) {
          assert.ok(t.failureMessages[0].includes("OracleViolation") &&
            t.failureMessages[0].includes("REGRESSION_" + id), t.failureMessages[0]);
          assert.equal(version, "old", "false positive " + id);
          assert.ok(!detected.has(name));
          detected.add(name);
        }
      }
    }
    assert.equal(detected.size, tests.filter(t => t.status === "failed").length);
    const hits = [...detected].sort();
    const previous = results.trials[engine][0];
    if (previous) assert.deepEqual(hits, previous.detected);
    results.trials[engine].push({ ms, detected: hits });
  }
}
for (const engine of engines) {
  const times = results.trials[engine].map(t => t.ms).sort((a, b) => a - b);
  console.log(engine, results.config[engine], "median ms", (times[2] + times[3]) / 2);
}
results.outcomes = {};
for (const [suite, examples] of Object.entries({ known: cases, generated })) {
  const buckets = { both: [], tenkei: [], tanstack: [], neither: [] };
  for (const [name, example] of Object.entries(examples)) {
    assert.deepEqual(observe(example, subjects.fixed), example.expected);
    const old = observe(example, subjects.old);
    const hits = engines.filter(engine => results.trials[engine][0].detected.includes(name));
    if (suite === "generated" && old === example.expected) {
      assert.deepEqual(hits, [], "false positive " + name);
      continue;
    }
    buckets[hits.length === 2 ? "both" : hits[0] ?? "neither"].push(name);
  }
  results.outcomes[suite] = buckets;
}
for (const engine of engines) results.trials[engine] = results.trials[engine].map(t => t.ms);
writeFileSync("results.json", JSON.stringify(results, null, 2) + "\n");
assert.equal(results.config.tanstack.passed, 17);
assert.equal(results.config.tenkei.passed, 17);
