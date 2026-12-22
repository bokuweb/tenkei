import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, rmSync } from "node:fs";
import { join } from "node:path";

const json = path => JSON.parse(readFileSync(path));
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(ORACLE_|TENKEI_)/.test(name)));

export function runHistory({ file, dir, engine, version, id, seed, extraEnv, allowMiss = false }) {
  const report = join(dir, "vitest.json");
  const record = join(dir, "record.json");
  const start = performance.now();
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run",
    file, "--reporter=json", "--outputFile=" + report], {
    env: {
      ...env, ENGINE: engine, VERSION: version, ...extraEnv, RECORD: record, MEASURE_PACKAGE: "1",
      ORACLE_PROPERTY: id, ORACLE_SEED: String(seed), ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated",
    },
    encoding: "utf8", timeout: 30000,
  });
  const wallMs = Math.round(performance.now() - start);
  assert.ok([0, 1].includes(child.status), child.error?.message ?? child.stderr);
  const suite = json(report);
  const active = suite.testResults.flatMap(t => t.assertionResults).filter(t => t.status !== "skipped");
  assert.equal(active.length, 1);
  const [test] = active;
  const data = json(record);
  rmSync(report);
  rmSync(record);
  assert.equal(data.calls, 1);
  assert.equal(data.checks, 1);
  if (!(allowMiss && test.status === "passed")) {
    assert.equal(test.status, data.index === undefined ? "passed" : "failed", test.failureMessages.join("\n"));
    if (data.index !== undefined) assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
  }
  assert.equal(child.status, Number(test.status === "failed"));
  return { ...data, status: test.status, wallMs, testMs: test.duration };
}
