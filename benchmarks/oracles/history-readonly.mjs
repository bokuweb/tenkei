import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import fc from "fast-check";
import { bounds, draws, rules } from "./history-cases/readonly/cases.mjs";
import { runHistory } from "./history-vitest.mjs";

const check = process.argv[2] === "--check";
const saved = join(import.meta.dirname, "history-readonly.json");
const output = resolve(process.argv[2] ?? saved);
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
const versions = Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "dayold", "dayfixed", "qsold", "qsfixed"]
  .map(name => [name, JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version]));
const before = rules("before");
const after = rules("after");
const direct = {};
for (const [id, [min, max]] of Object.entries(bounds)) {
  const row = direct[id] = { min, max, total: max - min + 1, beforeFailures: 0, afterFailures: 0 };
  for (let n = min; n <= max; n++) {
    const expected = after[id].expected(n);
    const actual = before[id].actual(n);
    if (!isDeepStrictEqual(after[id].actual(n), expected)) row.afterFailures++;
    if (!isDeepStrictEqual(actual, expected)) {
      row.beforeFailures++;
      row.first ??= { n, actual, expected };
    }
    if (id !== "iso") assert.deepEqual(actual[0], expected[0]);
  }
  assert.equal(row.afterFailures, 0);
  assert.ok(row.beforeFailures > 0);
}

const dir = mkdtempSync(join(tmpdir(), "history-readonly-"));
const repeats = check ? 1 : 5;
const trials = [];
try {
  for (const id of Object.keys(bounds)) {
    for (const seed of [42, 43, 44, 45, 46]) {
      const [input] = fc.sample(draws(id), { seed, numRuns: 1 });
      const trial = { id, seed, input };
      const expected = input.map(after[id].expected);
      for (const version of ["after", "before"]) {
        const actual = input.map((version === "before" ? before : after)[id].actual);
        const index = actual.findIndex((x, i) => !isDeepStrictEqual(x, expected[i]));
        const row = trial[version] = {};
        if (index >= 0) row.first = { index, n: input[index], actual: actual[index], expected: expected[index] };
        const engines = ["tanstack", "tenkei"];
        if (seed % 2) engines.reverse();
        for (let i = 0; i < repeats; i++) {
          for (const engine of engines) {
            const data = runHistory({ file: "history-cases/readonly/readonly.test.mjs", dir, engine, version, id, seed });
            assert.deepEqual(data.input, input);
            assert.deepEqual(data.expected, expected);
            assert.deepEqual(data.actual, actual);
            assert.equal(data.index, row.first?.index);
            const result = row[engine] ??= { status: data.status, wallMs: [], testMs: [] };
            assert.equal(result.status, data.status);
            result.wallMs.push(data.wallMs);
            result.testMs.push(data.testMs);
          }
          engines.reverse();
        }
      }
      trials.push(trial);
      console.log(id, seed, trial.before.tanstack.status, trial.before.tenkei.status);
    }
  }
  const report = {
    node: process.version, versions, timezone: process.env.TZ, repeats, runs: 1, path: "0", direct, trials,
  };
  if (check) {
    const stripTiming = (key, value) => ["node", "repeats", "testMs", "wallMs"].includes(key) ? undefined : value;
    const evidence = data => JSON.parse(JSON.stringify(data, stripTiming));
    assert.deepEqual(evidence(report), evidence(JSON.parse(readFileSync(saved))));
  } else {
    writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
