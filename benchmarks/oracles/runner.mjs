import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { seed } from "./subjects.mjs";

export function run(engine, file, fixedOnly = false, variables = {}) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(ORACLE_|ACME_ORACLE_|OTHER_ORACLE_|TENKEI_REPLAY_SIBLINGS|TENKEI_EXPECT_CASE|SIBLING_LOG|TRANSFER_|JOB_REQUIRE_SECOND|JOB_RUNS|JOB_PROFILE)/.test(key)));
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
