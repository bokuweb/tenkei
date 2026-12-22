import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createRequire } from "node:module";
import fc from "fast-check";
import { histories, operations, rules } from "./history-cases/matched/cases.mjs";
import { runHistory } from "./history-vitest.mjs";

const check = process.argv[2] === "--check";
const saved = join(import.meta.dirname, "history-matched.json");
const output = resolve(process.argv[2] ?? saved);
process.chdir(import.meta.dirname);
const require = createRequire(new URL("./history-cases/matched/package.json", import.meta.url));
const semver = { before: require("semver-old"), after: require("semver-fixed") };
const versions = {
  node: process.version,
  vitest: require("vitest/package.json").version,
  fastCheck: require("fast-check/package.json").version,
  oracles: require("@tanstack/oracles/package.json").version,
  before: require("semver-old/package.json").version,
  after: require("semver-fixed/package.json").version,
};
const trials = [];
const dir = mkdtempSync(join(tmpdir(), "history-matched-"));
try {
  for (const [id, rule] of Object.entries(rules)) {
    const values = Object.keys(rule.expected);
    const witnesses = values.filter(v => rule.evaluate(semver.before, v) !== rule.expected[v]);
    assert.ok(witnesses.length > 0, id);
    for (const v of values) assert.equal(rule.evaluate(semver.after, v), rule.expected[v], id + " " + v);
    for (const seed of [42, 43, 44, 45, 46]) {
      const [input] = fc.sample(histories(rule), { seed, numRuns: 1 });
      const expected = input.map(v => rule.expected[v]);
      for (const version of ["before", "after"]) {
        const actual = input.map(v => rule.evaluate(semver[version], v));
        const first = actual.findIndex((v, i) => v !== expected[i]);
        const rows = [];
        const engines = ["tanstack", "tenkei"];
        if ((seed % 2 === 0) === (version === "before")) engines.reverse();
        for (const engine of engines) {
          const data = runHistory({
            file: "history-cases/matched/matched.test.mjs", dir, engine, version, id, seed, allowMiss: true,
          });
          const { status, wallMs, testMs } = data;
          if (first < 0) assert.equal(status, "passed");
          assert.ok(wallMs > 0 && testMs > 0);
          const row = { index: null, ...data };
          assert.deepEqual(row, {
            engine, predicate: id, input, expected, actual, clock: "none",
            budget: { runs: 1, operations, path: "0", shrink: false },
            calls: 1, checks: 1, executions: operations, index: first < 0 ? null : first,
            status, wallMs, testMs,
          });
          rows.push(row);
        }
        trials.push({ id, seed, version, rows });
        console.log(id, seed, version, rows.map(row => row.status));
      }
    }
  }
  const report = { versions, trials };
  if (check) {
    const strip = (key, value) => ["node", "wallMs", "testMs"].includes(key) ? undefined : value;
    assert.deepEqual(JSON.parse(JSON.stringify(report), strip), JSON.parse(readFileSync(saved), strip));
  } else {
    writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
