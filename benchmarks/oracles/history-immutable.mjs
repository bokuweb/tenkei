import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import fc from "fast-check";
import { runHistory } from "./history-vitest.mjs";

const output = resolve(process.argv[2] ?? join(import.meta.dirname, "history-immutable.json"));
process.chdir(import.meta.dirname);
const versions = Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "queueold", "queuefixed"]
  .map(name => [name, JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version]));
const repeats = 5;
const trials = [];
const dir = mkdtempSync(join(import.meta.dirname, "history-immutable-run-"));

try {
  for (const seed of [42, 43, 44, 45, 46]) {
    const [[second, delay]] = fc.sample(fc.tuple(
      fc.integer({ min: 1, max: 99 }), fc.integer({ min: 1, max: 200 }),
    ), { seed, numRuns: 1 });
    for (const id of ["sampled", "boundary", "count"]) {
      const last = id === "sampled" ? second + delay : 101;
      const trial = { seed, id, input: [0, second, last], expected: [[0, 0], [1, second], [2, Math.max(100, last)]] };
      for (const version of ["after", "before"]) {
        const late = version === "before" && last > 100 && last < second + 100;
        const actual = late ? [[0, 0], [1, second], [2, second + 100]] : trial.expected;
        const row = trial[version] = { actual };
        const engines = ["tanstack", "tenkei"];
        if (seed % 2) engines.reverse();
        for (let i = 0; i < repeats; i++) {
          for (const engine of engines) {
            const data = runHistory({ file: "history-cases/immutable.test.mjs", dir, engine, version, id, seed });
            assert.deepEqual(data.input, trial.input);
            assert.equal(data.completed, 3);
            assert.deepEqual(data.actual, actual);
            assert.deepEqual(data.expected, trial.expected);
            assert.equal(data.index, late && id !== "count" ? 2 : undefined);
            const result = row[engine] ??= { index: data.index, status: data.status, wallMs: [], testMs: [] };
            assert.equal(data.status, result.status);
            result.wallMs.push(data.wallMs);
            result.testMs.push(data.testMs);
          }
          engines.reverse();
        }
      }
      trials.push(trial);
      console.log(seed, id, trial.before.tanstack.status, trial.before.tenkei.status);
    }
  }
  writeFileSync(output, JSON.stringify({ node: process.version, versions, repeats, runs: 1, path: "0", trials }, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
