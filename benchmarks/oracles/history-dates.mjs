import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const output = resolve(process.argv[2] ?? join(import.meta.dirname, "history-dates.json"));
process.chdir(import.meta.dirname);
const dir = mkdtempSync(join(tmpdir(), "history-dates-"));
const json = path => JSON.parse(readFileSync(path));
const seed = "42";
const results = {
  node: process.version, seed, path: "0", runs: 1,
  versions: Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "before", "after"].map(name =>
    [name, json((["before", "after"].includes(name) ? "history-cases/" : "") + "node_modules/" + name + "/package.json").version])),
  trials: [],
};
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(ORACLE_|TENKEI_)/.test(name)));
function replay(id, mode, version, engine) {
  const report = join(dir, "vitest.json");
  const record = join(dir, "record.json");
  const start = performance.now();
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run",
    "history-cases/dates.test.mjs", "--reporter=json", "--outputFile=" + report], {
    env: {
      ...env, ENGINE: engine, VERSION: version, DATE_MODE: mode, RECORD: record, MEASURE_PACKAGE: "1",
      ORACLE_PROPERTY: id, ORACLE_SEED: seed, ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated",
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
  assert.equal(data.mode, mode);
  const hours = id === "hours";
  const correct = hours ? [1, -1] : [1, 1];
  assert.deepEqual(data.input, hours ? [60, -61] : [20, 9]);
  assert.deepEqual(data.actual, version === "after" ? correct : hours ? [1, -2] : [1, 0]);
  const consumed = mode === "shallow" && engine === "tanstack";
  assert.deepEqual(data.expected, consumed ? [] : correct);
  const detected = version === "before" && !consumed && mode !== "count";
  assert.equal(data.index, detected ? 1 : undefined);
  if (data.index !== undefined) {
    assert.equal(data.index, 1);
    assert.equal(version, "before");
    assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
  }
  assert.equal(test.status, data.index === undefined ? "passed" : "failed", test.failureMessages.join("\n"));
  assert.equal(child.status, Number(test.status === "failed"));
  return { ...data, status: test.status, wallMs, testMs: test.duration };
}

try {
  for (const id of ["hours", "overlap"]) {
    for (const mode of ["read", "shallow", "count"]) {
      for (const version of ["before", "after"]) {
        const engines = ["tanstack", "tenkei"];
        const rows = {};
        for (let i = 0; i < 5; i++) {
          for (const engine of engines) {
            const { wallMs, testMs, ...data } = replay(id, mode, version, engine);
            const row = rows[engine] ??= { engine, id, mode, version, data, wallMs: [], testMs: [] };
            assert.deepEqual(data, row.data);
            row.wallMs.push(wallMs);
            row.testMs.push(testMs);
          }
          engines.reverse();
        }
        results.trials.push(...Object.values(rows));
        console.log(id, mode, version, rows.tanstack.data.status, rows.tenkei.data.status);
      }
    }
  }
  writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
