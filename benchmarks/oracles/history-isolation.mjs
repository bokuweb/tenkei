import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const json = path => JSON.parse(readFileSync(path));
const pkg = name => json("node_modules/" + name + "/package.json").version;
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(ORACLE_|TENKEI_)/.test(k)));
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
  const file = join(dir, [engine, version, scenario, view].join("-"));
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run",
    "history-cases/isolation.test.mjs", "-t", " (owner|successor)$",
    "--reporter=json", "--outputFile=" + file], {
    env: { ...env, LOCAL_API: local, ENGINE: engine, VERSION: version,
      SCENARIO: scenario, VIEW: view, RECORD: file + ".trace" },
    encoding: "utf8", timeout: 30000,
  });
  assert.ok([0, 1].includes(child.status), child.error?.message ?? child.stderr);
  const tests = json(file).testResults.flatMap(t => t.assertionResults).filter(t => t.status !== "skipped");
  assert.deepEqual(tests.map(t => t.title), ["owner", "successor"]);
  assert.equal(tests[0].status, "passed");
  const result = tests[1];
  assert.ok(["passed", "failed"].includes(result.status));
  assert.equal(child.status, Number(result.status === "failed"));
  if (child.status) assert.match(result.failureMessages.join("\n"), /ownership/);
  const trace = json(file + ".trace");
  assert.deepEqual(trace.seen.map(s => s.name), ["owner", "successor"]);
  assert.deepEqual(trace.seen[0].trace, []);
  const violations = JSON.parse(wasm.auditIsolation(JSON.stringify(trace.events)));
  return { trace, violations, status: result.status };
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
