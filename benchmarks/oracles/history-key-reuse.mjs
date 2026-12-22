import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { runSeries } from "./history-series.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const pkg = name => JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version;
const lock = path => readFileSync(path + "/Cargo.lock", "utf8").split('name = "quick_cache"')[1].split("[[package]]")[0];
const releases = ["before", "after"];
const versions = {
  oracles: pkg("@tanstack/oracles"), vitest: pkg("vitest"),
  queue: [pkg("queueold"), pkg("queuefixed")],
  application: lock("key-cache").match(/version = "([^"]+)"/)[1],
  cache: releases.map(v => lock("cache-invalidation/" + v).match(/#([a-f0-9]{40})"/)[1]),
};
const cases = [
  ["queue", ["late", "recovered", "same-value", "guarded", "outside"]],
  ["application", ["guard-insert", "drop", "naive", "different-key"]],
  ["cache", ["overweight", "normal"]],
];
const labels = ["load", "reuse", "finish"];
const trials = [];
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "key-reuse-"));
const local = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;

function compare(subject, scenario, version) {
  const trial = { subject, scenario, version };
  for (const view of ["final", "sequence"]) {
    const run = engine => runSeries({ dir, local, wasm, suite: "key-reuse", labels, engine, version, scenario, view });
    const a = run("tanstack");
    const b = run("tenkei");
    assert.deepEqual(a.trace, b.trace);
    const { rows, events, seen } = a.trace;
    assert.deepEqual(seen.map(s => s.trace.length), [0, 0, 1]);
    assert.deepEqual(rows.map(row => row.value), [null, subject === "cache" ? null : 1, scenario === "overweight" ? null : 2]);
    const evidence = { rows, events, violations: a.violations };
    if (trial.evidence) assert.deepEqual(evidence, trial.evidence);
    else trial.evidence = evidence;
    trial[view] = { observed: seen[2].trace[0].value, tanstack: a.status, tenkei: b.status };
  }
  const stale = scenario === "naive" || (version === "before" &&
    ["late", "recovered", "same-value", "overweight"].includes(scenario));
  const expectedFinal = {
    late: 0, naive: 0, overweight: 7,
  };
  const cleanValue = scenario === "overweight" ? null : 2;
  assert.equal(trial.evidence.rows[2].final, stale ? (expectedFinal[scenario] ?? 2) : cleanValue);
  if (subject === "cache") assert.equal(trial.evidence.rows[2].reader, trial.evidence.rows[2].final);
  assert.equal(trial.final.observed, trial.evidence.rows[2].final);
  const expected = [];
  if (stale && subject === "queue") expected.push("afterCancel");
  if (stale) expected.push("staleWrite");
  assert.deepEqual(trial.evidence.violations.map(v => v.kind), expected);
  if (!stale) {
    for (const view of [trial.final, trial.sequence]) {
      assert.equal(view.tanstack, "passed");
      assert.equal(view.tenkei, "passed");
    }
  }
  console.error(subject, scenario, version, trial.final.tanstack, trial.final.tenkei,
    trial.sequence.tanstack, trial.sequence.tenkei);
  trials.push(trial);
}

try {
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  for (const [subject, scenarios] of cases) {
    for (const scenario of scenarios) {
      for (const version of subject === "application" ? ["application"] : releases) {
        compare(subject, scenario, version);
      }
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const report = { versions, trials };
if (process.argv.includes("--check")) assert.deepEqual(report, JSON.parse(readFileSync("history-key-reuse.json")));
else console.log(JSON.stringify(report, null, 2));
