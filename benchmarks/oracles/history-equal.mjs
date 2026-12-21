import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runHistory } from "./history-vitest.mjs";

const adapter = process.argv.includes("--vitest");
const quick = process.argv.includes("--quick");
const file = process.argv.slice(2).find(arg => arg !== "--vitest" && arg !== "--quick");
const output = resolve(file ?? join(import.meta.dirname, adapter ? "history-equal-vitest.json" : "history-equal.json"));
process.chdir(import.meta.dirname);
const versionOf = path => JSON.parse(readFileSync(path + "/package.json")).version;
const versions = {
  node: process.version,
  oracles: versionOf("node_modules/@tanstack/oracles"),
  vitest: versionOf("node_modules/vitest"),
  fastCheck: versionOf("node_modules/fast-check"),
  before: versionOf("node_modules/queuefixed"),
  after: versionOf("history-cases/equal/node_modules/p-queue"),
};
const seed = 42;
const repeats = adapter || quick ? 1 : 5;
const trials = [];
const dir = mkdtempSync(join(tmpdir(), "history-equal-"));
const indexed = times => times.map((at, i) => [i, at]);

function replay(input, engine, clock, version, starts) {
  const data = runHistory({
    file: "history-cases/equal/window.test.mjs", dir, engine, version, id: "window", seed,
    extraEnv: { HISTORY_CLOCK: clock, ARRIVALS: JSON.stringify(input) },
  });
  assert.deepEqual(data.input, input);
  assert.deepEqual(data.modelInput, input);
  assert.deepEqual(data.checkInput, input);
  assert.deepEqual(data.added, indexed(input));
  assert.equal(data.completed, 3);
  assert.deepEqual(data.started, indexed(starts));
  assert.deepEqual(data.seen, data.started);
  assert.equal(data.index, starts[2] < 200 ? 2 : undefined);
  return data;
}

try {
  for (const [input, tanstack, tenkei] of [
    [[0, 99, 100], [0, 100, 101], [0, 100, 100]],
    [[0, 99, 101], [0, 100, 200], [0, 100, 200]],
    [[0, 100, 100], [0, 101, 201], [0, 100, 100]],
    [[0, 100, 101], [0, 101, 101], [0, 100, 200]],
  ]) {
    for (const version of ["after", "before"]) {
      const rows = [];
      for (const clock of adapter ? ["vitest"] : ["tanstack", "tenkei"]) {
        const starts = version === "after" ? [0, 100, 200] : clock === "tenkei" ? tenkei : tanstack;
        for (const engine of adapter ? ["tenkei"] : ["tanstack", "tenkei"]) {
          rows.push({ engine, clock, starts, wallMs: [], testMs: [] });
        }
      }
      for (let i = 0; i < repeats; i++) {
        for (const row of i % 2 ? rows.toReversed() : rows) {
          const data = replay(input, row.engine, row.clock, version, row.starts);
          row.status = data.status;
          row.index = data.index;
          row.wallMs.push(data.wallMs);
          row.testMs.push(data.testMs);
        }
      }
      trials.push({ input, version, rows });
      console.log(input, version, rows.map(row => row.status));
    }
  }
  if (!quick || file) writeFileSync(output, JSON.stringify({ versions, seed, path: "0", runs: 1, repeats, trials }, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
