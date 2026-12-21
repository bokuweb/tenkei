import assert from "node:assert/strict";
import { runHistory } from "./history-vitest.mjs";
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
function replay(id, mode, version, engine) {
  const data = runHistory({
    file: "history-cases/dates.test.mjs", dir, engine, version, id, seed, extraEnv: { DATE_MODE: mode },
  });
  assert.equal(data.mode, mode);
  const hours = id === "hours";
  const correct = hours ? [1, -1] : [1, 1];
  assert.deepEqual(data.input, hours ? [60, -61] : [20, 9]);
  assert.deepEqual(data.actual, version === "after" ? correct : hours ? [1, -2] : [1, 0]);
  const consumed = mode === "shallow" && engine === "tanstack";
  assert.deepEqual(data.expected, consumed ? [] : correct);
  const detected = version === "before" && !consumed && mode !== "count";
  assert.equal(data.index, detected ? 1 : undefined);
  return data;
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
