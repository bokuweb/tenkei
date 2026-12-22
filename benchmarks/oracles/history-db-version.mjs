import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { runSeries } from "./history-series.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const large = 2n ** 53n;
const update = [
  { start: 0 },
  { commit: { owner: 0, key: "k", base: null, version: [1, String(large)], deleted: false } },
  { commit: { owner: 0, key: "k", base: [1, String(large)], version: [1, String(large + 1n)], deleted: false } },
  { end: 0 },
];
assert.deepEqual(JSON.parse(wasm.auditIsolation(JSON.stringify(update))), []);
update[2].commit.version[1] = String(large);
assert.deepEqual(JSON.parse(wasm.auditIsolation(JSON.stringify(update))), [{ index: 2, kind: "staleWrite" }]);

const pkg = name => JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version;
const releases = ["before", "after"];
const versions = {
  oracles: pkg("@tanstack/oracles"), vitest: pkg("vitest"),
  rusqlite: readFileSync("version-db/Cargo.lock", "utf8").match(/name = "rusqlite"\s+version = "([^"]+)"/)[1],
  fjall: releases.map(v => readFileSync("fjall-version/" + v + "/Cargo.lock", "utf8")
    .match(/fjall\.git\?rev=[a-f0-9]+#([a-f0-9]{40})"/)[1]),
};
const labels = ["snapshot", "delete", "recreate", "release"];
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "db-version-"));
const local = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;
const trials = [];

function compare(scenario, version) {
  const trial = { scenario, version };
  const app = version === "application";
  const stale = app ? ["revision-only", "later-owner"].includes(scenario) : version === "before" && scenario !== "get";
  for (const view of ["final", "attempts"]) {
    const run = engine => runSeries({ dir, local, wasm, suite: "db-version", labels, engine, version, scenario, view });
    const a = run("tanstack");
    const b = run("tenkei");
    assert.deepEqual(a.trace, b.trace);
    const { rows, events, seen } = a.trace;
    assert.deepEqual(seen.map(s => s.trace.length), [0, 0, 0, 1]);
    assert.deepEqual(rows[3].attempts, stale ? [1] : scenario === "guarded" ? [0] : [0, 1]);
    const evidence = { rows, events, violations: a.violations };
    if (trial.evidence) assert.deepEqual(evidence, trial.evidence);
    else trial.evidence = evidence;
    trial[view] = { observed: seen[3].trace[0].value, tanstack: a.status, tenkei: b.status };
    if (!stale) {
      assert.equal(a.status, "passed");
      assert.equal(b.status, "passed");
    }
  }
  const { events, rows, violations } = trial.evidence;
  assert.deepEqual(violations.map(v => v.kind), stale ? [app ? "staleWrite" : "staleRead"] : []);
  if (app) {
    const implicit = events.map(e => {
      if (!e.commit) return e;
      const { owner, key, deleted } = e.commit;
      return { [deleted ? "invalidate" : "write"]: { owner, key } };
    });
    trial.ownerOnly = JSON.parse(wasm.auditIsolation(JSON.stringify(implicit)));
    assert.deepEqual(rows.map(r => r.value), [10, null, 20, stale ? 11 : scenario === "retry" ? 21 : 20]);
  } else {
    const old = scenario === "missing" ? null : 3;
    const latest = scenario === "equal" ? 3 : 5;
    assert.deepEqual(rows.map(r => r.size), [old, null, latest, latest]);
    assert.deepEqual(rows.map(r => r.result), [null, null, null, stale ? old : latest]);
  }
  console.error(scenario, version, trial.final.tanstack, trial.final.tenkei, trial.attempts.tanstack, trial.attempts.tenkei);
  trials.push(trial);
}

try {
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  for (const scenario of ["guarded", "retry", "revision-only", "later-owner"]) compare(scenario, "application");
  for (const scenario of ["size", "equal", "missing", "get"]) {
    for (const version of releases) compare(scenario, version);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const report = { versions, trials };
if (process.argv.includes("--check")) assert.deepEqual(report, JSON.parse(readFileSync("history-db-version.json")));
else console.log(JSON.stringify(report, null, 2));
