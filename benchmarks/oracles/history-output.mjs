import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runHistory } from "./history-vitest.mjs";

const baseline = process.argv.includes("--baseline");
const output = process.argv.slice(2).find(arg => arg !== "--baseline");
const file = output ? resolve(output) : join(import.meta.dirname, baseline ? "history-output-before.json" : "history-output.json");
const local = process.env.LOCAL_CORE ? { LOCAL_CORE: resolve(process.env.LOCAL_CORE) } : {};
process.chdir(import.meta.dirname);
const seed = 42;
const results = {
  node: process.version, seed, path: "0", runs: 1, baseline,
  versions: Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "queueold", "queuefixed"].map(name =>
    [name, JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version])),
  trials: [],
};
const dir = mkdtempSync(join(tmpdir(), "history-output-"));
function replay(id, mode, version, engine) {
  const data = runHistory({
    file: "history-cases/output.test.mjs", dir, engine, version, id, seed, extraEnv: { ...local, OUTPUT_MODE: mode },
  });
  const old = version === "before";
  const sorted = mode === "sort" && engine === "tanstack";
  const lost = baseline && engine === "tenkei" && ["retry", "code"].includes(mode);
  const raw = id === "fifo" ? (old ? [1, 0] : [0, 1]) : (old ? "ETIMEDOUT" : "CANCELLED");
  assert.equal(data.mode, mode);
  assert.deepEqual(data.raw, raw);
  assert.deepEqual(data.seen, lost ? null : sorted ? [0, 1] : raw);
  const detected = lost ? mode === "code" : old && !sorted && mode !== "count";
  assert.equal(data.index, detected ? 0 : undefined);
  return data;
}

try {
  for (const [id, modes] of [["fifo", ["copy", "sort", "count"]], ["cancel", ["project", "retry", "code"]]]) {
    for (const mode of modes) {
      for (const version of ["after", "before"]) {
        const engines = ["tanstack", "tenkei"];
        const rows = {};
        for (let repeat = 0; repeat < 5; repeat++) {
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
  writeFileSync(file, JSON.stringify(results, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
