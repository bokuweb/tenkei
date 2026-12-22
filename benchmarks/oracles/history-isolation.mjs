import assert from "node:assert/strict";
import { runSeries } from "./history-series.mjs";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const json = path => JSON.parse(readFileSync(path));
const pkg = name => json("node_modules/" + name + "/package.json").version;
const versions = {
  oracles: pkg("@tanstack/oracles"), vitest: pkg("vitest"),
  queue: [pkg("queueold"), pkg("queuefixed")],
  tokio: ["before", "after"].map(v => readFileSync("tokio-notify/" + v + "/Cargo.lock", "utf8")
    .match(/name = "tokio"\s+version = "([^"]+)"/)[1]),
};
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "isolation-"));
const local = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;
const trials = [];

function run(engine, version, scenario, view) {
  const row = runSeries({
    dir, local, wasm, suite: "isolation", labels: ["owner", "successor"], engine, version, scenario, view,
  });
  assert.deepEqual(row.trace.seen[0].trace, []);
  return row;
}

try {
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  for (const view of ["result", "ledger", "permit"]) {
    const tokio = view === "permit";
    const scenarios = tokio ? ["poll", "enable", "drop", "registered"] : ["inside", "outside"];
    if (view === "ledger") scenarios.push("redirect");
    for (const scenario of scenarios) {
      const trial = { scenario, view };
      for (const version of ["before", "after"]) {
        const a = run("tanstack", version, scenario, view);
        const b = run("tenkei", version, scenario, view);
        assert.deepEqual(b.trace, a.trace);
        const affected = version === "before" && ["poll", "enable", "inside"].includes(scenario);
        const value = tokio ? !affected : affected && view === "ledger" ? [0, 1] : [1];
        const expected = [{ checkpoint: tokio ? "permit" : "writes", value }];
        const redirected = scenario === "redirect";
        if (redirected) expected.unshift({ checkpoint: "outcome", value: "cancelled" });
        assert.deepEqual(a.trace.seen[1].trace, expected);
        assert.deepEqual(a.trace.writes, tokio ? [] : affected ? [0, 1] : [1]);
        const violations = [];
        if (!tokio && affected) violations.push({ index: 4, kind: "afterCancel" });
        if (redirected) violations.push({ index: 4, kind: "crossHistory" });
        assert.deepEqual(a.violations, violations);
        if (redirected || !affected || view === "result") {
          for (const row of [a, b]) assert.equal(row.status, redirected ? "failed" : "passed");
        }
        trial[version] = { ...a.trace, violations: a.violations, tanstack: a.status, tenkei: b.status };
      }
      console.error(scenario, view, trial.before.tanstack, trial.before.tenkei);
      if (view === "ledger" && scenario !== "redirect") {
        const result = trials.find(t => t.scenario === scenario && t.view === "result");
        for (const v of ["before", "after"]) assert.deepEqual(trial[v].events, result[v].events);
      }
      trials.push(trial);
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const report = { versions, trials };
if (process.argv.includes("--check")) assert.deepEqual(report, json("history-isolation.json"));
else console.log(JSON.stringify(report, null, 2));
