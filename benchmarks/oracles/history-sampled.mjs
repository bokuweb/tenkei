import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runHistory } from "./history-vitest.mjs";

const boundary = process.argv[2] === "--boundary";
const file = boundary ? "history-boundary.json" : "history-sampled.json";
const output = resolve(process.argv[boundary ? 3 : 2] ?? join(import.meta.dirname, file));
process.chdir(import.meta.dirname);
const versions = Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "before", "after"].map(name => {
  const prefix = ["before", "after"].includes(name) ? "history-cases/" : "";
  return [name, JSON.parse(readFileSync(prefix + "node_modules/" + name + "/package.json")).version];
}));
const baseline = boundary && JSON.parse(readFileSync("history-sampled.json")).trials
  .find(t => t.id === "czech" && t.seed === 46).input;
const dir = mkdtempSync(join(tmpdir(), "history-sampled-"));
const trials = [];
const repeats = 5;
const affected = {
  french: n => n > 1,
  czech: n => n === 1,
  seconds: n => n < 0 && n > -1000,
};

try {
  for (const [id, triggers] of Object.entries(affected)) {
    for (const seed of [42, 43, 44, 45, 46]) {
      if (boundary && (id !== "czech" || seed !== 46)) continue;
      const trial = { id, seed };
      for (const version of ["before", "after"]) {
        const engines = ["tanstack", "tenkei"];
        if (seed % 2) engines.reverse();
        let reference;
        trial[version] = {};
        for (let repeat = 0; repeat < repeats; repeat++) {
          for (const engine of engines) {
            const { input, actual, expected, index, status, wallMs, testMs } = runHistory({
              file: "history-cases/sampled.test.mjs", dir, engine, version, id, seed,
              extraEnv: { DRAW_MODE: boundary ? "boundary" : "sampled" },
            });
            reference ??= { actual, expected };
            assert.deepEqual({ actual, expected }, reference);
            if (boundary) assert.deepEqual(input, [1, 31, ...baseline.slice(2)]);
            trial.input ??= input;
            assert.deepEqual(input, trial.input);
            assert.equal(input.length, 32);
            assert.equal(actual.length, 32);
            assert.equal(expected.length, 32);
            assert.deepEqual(actual.map((v, i) => v !== expected[i]),
              input.map(n => version === "before" && triggers(n)));
            const witness = input.findIndex(triggers);
            if (version === "before" && witness >= 0) {
              trial.witness = { index: witness, input: input[witness], actual: actual[witness], expected: expected[witness] };
            }
            if (index !== undefined) {
              assert.equal(version, "before");
              assert.equal(index, witness);
            }
            const row = trial[version][engine] ??= { index, status, wallMs: [], testMs: [] };
            assert.equal(row.index, index);
            assert.equal(row.status, status);
            row.wallMs.push(wallMs);
            row.testMs.push(testMs);
          }
          engines.reverse();
        }
      }
      trials.push(trial);
      console.log(id, seed, trial.before.tanstack.status, trial.before.tenkei.status);
    }
  }
  writeFileSync(output, JSON.stringify({
    node: process.version, versions, repeats, path: "0", runs: 1, trials,
  }, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
