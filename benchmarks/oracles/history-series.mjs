import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const json = path => JSON.parse(readFileSync(path));
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(ORACLE_|TENKEI_)/.test(k)));

export function runSeries({ dir, local, wasm, suite, labels, engine, version, scenario, view }) {
  const file = join(dir, [engine, version, scenario, view].join("-"));
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run",
    "history-cases/" + suite + ".test.mjs", "-t", " (" + labels.join("|") + ")$",
    "--reporter=json", "--outputFile=" + file], {
    env: { ...env, LOCAL_API: local, ENGINE: engine, VERSION: version,
      SCENARIO: scenario, VIEW: view, RECORD: file + ".trace" },
    encoding: "utf8", timeout: 30000,
  });
  assert.ok([0, 1].includes(child.status), child.error?.message ?? child.stderr);
  const tests = json(file).testResults.flatMap(t => t.assertionResults).filter(t => t.status !== "skipped");
  assert.deepEqual(tests.map(t => t.title), labels);
  for (const test of tests.slice(0, -1)) assert.equal(test.status, "passed", test.failureMessages.join("\n"));
  const result = tests.at(-1);
  assert.ok(["passed", "failed"].includes(result.status));
  assert.equal(child.status, Number(result.status === "failed"));
  if (child.status) assert.match(result.failureMessages.join("\n"), /ownership/);
  const trace = json(file + ".trace");
  assert.deepEqual(trace.seen.map(s => s.name), labels);
  const violations = JSON.parse(wasm.auditIsolation(JSON.stringify(trace.events)));
  return { trace, violations, status: result.status };
}
