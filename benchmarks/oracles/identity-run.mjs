import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const dir = mkdtempSync(".generated/identity-");
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("ORACLE_")));

function fixture(engine, id, count) {
  const tenkei = engine === "tenkei";
  return `
import { test } from "vitest";
import fc from "fast-check";
import * as api from "${tenkei ? "../../../../npm/dist/npm/oracle-core.js" : "@tanstack/oracles"}";
const values = fc.integer({ min: 0, max: 100 });
const arbitrary = ${tenkei ? "api.fastCheckCampaign(params => fc.sample(values, params))" : "values"};
for (let i = 0; i < ${count}; i++) {
  api.oracleProperty({
    id: "${id}",
    law: { statement: "Double each integer", authority: "arithmetic", limits: "One integer" },
    histories: { arbitrary, runs: 30, fixedSeeds: [1] },
    model: n => n * 2,
    driver: (n, observe) => observe("doubled", n * 2),
    check: (_, trace, expected) => api.differs("doubled", "doubled", trace[0].value, expected) ?? api.pass,
  }, (name, body, timeout) => test(name, body, timeout));
}
`;
}

function run(files, isolated) {
  const report = join(dir, "report.json");
  rmSync(report, { force: true });
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run",
    ...files.map(name => join(dir, name + ".test.mjs")), "--maxWorkers=1",
    ...(isolated ? [] : ["--no-isolate"]), "--reporter=json", "--outputFile=" + report], {
    env: { ...env, ORACLE_SEED: "42" }, encoding: "utf8", timeout: 30000,
  });
  assert.equal(child.status, files.length === 1 ? 1 : 0, child.error?.message ?? child.stderr);
  const { testResults } = JSON.parse(readFileSync(report));
  assert.equal(testResults.length, files.length);
  return testResults;
}

try {
  for (const engine of ["tanstack", "tenkei"]) {
    writeFileSync(join(dir, "duplicate.test.mjs"), fixture(engine, "fixture.twice", 2));
    for (const name of ["fixed", "renamed"]) {
      writeFileSync(join(dir, name + ".test.mjs"), fixture(engine, "fixture.doubles", 1));
    }
    for (const isolated of [true, false]) {
      const [duplicate] = run(["duplicate"], isolated);
      assert.match(duplicate.message, /oracleProperty fixture\.twice: another oracleProperty in this file has this id/);
      for (const file of run(["fixed", "renamed"], isolated)) {
        assert.ok(file.assertionResults.some(t => t.fullName.startsWith("fixture.doubles") && t.status === "passed"));
      }
      console.log(engine, { isolated }, "duplicate rejected, both files passed");
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
