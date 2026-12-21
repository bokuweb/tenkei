import { queueCases as cases } from "./queue-cases.mjs";
import assert from "node:assert/strict";
import { runHistory } from "./history-vitest.mjs";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const timeout = process.argv[2] === "--timeout";
const ids = timeout ? ["timeout"] : ["marker", "filter", "reentrant", "drained", "aborted"];
const output = resolve(process.argv[timeout ? 3 : 2] ??
  join(import.meta.dirname, timeout ? "history-timeout.json" : "history-queue.json"));
process.chdir(import.meta.dirname);
const dir = mkdtempSync(join(tmpdir(), "history-queue-"));
const json = path => JSON.parse(readFileSync(path));
const seed = "42";
const results = {
  node: process.version, seed, path: "0", runs: 1,
  versions: Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "dayold", "dayfixed", "qsold", "qsfixed", "queueold", "queuefixed"].map(name =>
    [name, json("node_modules/" + name + "/package.json").version])),
  trials: [],
};
function replay(id, mode, version, engine) {
  const data = runHistory({
    file: "history-cases/queue.test.mjs", dir, engine, version, id, seed, extraEnv: { BATCH_MODE: mode },
  });
  assert.equal(data.mode, mode);
  const correct = [cases[id].expected];
  assert.deepEqual(data.input, [id]);
  assert.equal(data.actual.length, 1);
  if (version === "after") assert.deepEqual(data.actual, correct);
  else if (id === "timeout") assert.deepEqual(data.actual, [{ rejected: false, started: ["invalid", "valid"] }]);
  else assert.notDeepEqual(data.actual, correct);
  const consumed = mode === "shallow" && engine === "tanstack";
  assert.deepEqual(data.expected, consumed ? [] : correct);
  const detected = version === "before" && !consumed && mode !== "count";
  assert.equal(data.index, detected ? 0 : undefined);
  return data;
}

try {
  for (const id of ids) {
    for (const mode of ["read", "shallow", "count"]) {
      for (const version of ["before", "after"]) {
        const engines = ["tanstack", "tenkei"];
        const rows = {};
        for (let i = 0; i < 3; i++) {
          for (const engine of engines) {
            const { wallMs, testMs, ...data } = replay(id, mode, version, engine);
            const row = rows[engine] ??= { engine, id, mode, version, data, wallMs: [], testMs: [] };
            assert.deepEqual(data, row.data);
            row.wallMs.push(wallMs);
            row.testMs.push(testMs);
          }
          engines.reverse();
        }
        assert.deepEqual(rows.tenkei.data.actual, rows.tanstack.data.actual);
        results.trials.push(...Object.values(rows));
        console.log(id, mode, version, rows.tanstack.data.status, rows.tenkei.data.status);
      }
    }
  }
  writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
