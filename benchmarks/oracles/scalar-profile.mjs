import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { loadTenkei } from "../../npm/dist/npm/node-loader.js";
import { differs } from "../../npm/dist/npm/oracle-core.js";
import { subjects } from "./subjects.mjs";
import { scenarios } from "./transfer.mjs";

const wasm = await loadTenkei();
const baseline = await import("../../npm/dist/baseline/npm/oracle-core.js");
const input = JSON.stringify({ law: "stream", expected: [["string", "a=b"]], actual: [["string", "a=b"]] });
const runs = 16384;
const trials = [];
for (let i = 0; i <= 10; i++) {
  const trial = {};
  const start = performance.now();
  const rows = fc.sample(scenarios.filter.inputs, { seed: 0, numRuns: runs });
  trial.generate = performance.now() - start;
  assert.equal(rows.length, runs);
  const operations = {
    clone: row => structuredClone(row).length === row.length,
    driver: row => scenarios.filter.observe(subjects.fixed, row) === "a=b",
    before: () => baseline.differs("value", "stream", "a=b", "a=b") === undefined,
    after: () => differs("value", "stream", "a=b", "a=b") === undefined,
    wasm: () => wasm.compareObservations(input) === "null",
  };
  const entries = Object.entries(operations);
  for (const [name, step] of i % 2 ? entries : entries.reverse()) {
    let passed = 0;
    const repetitions = name === "clone" ? 4 : 1;
    const begin = performance.now();
    for (const row of rows) {
      for (let n = 0; n < repetitions; n++) if (step(row)) passed++;
    }
    trial[name] = performance.now() - begin;
    assert.equal(passed, runs * repetitions);
  }
  if (i) trials.push(trial);
}
writeFileSync(process.argv[2] ?? new URL("scalar-profile.json", import.meta.url),
  JSON.stringify({ node: process.version, platform: process.platform, arch: process.arch, runs, trials }, null, 2) + "\n");
