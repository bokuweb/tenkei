import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("ORACLE_")));
const directory = mkdtempSync(join(tmpdir(), "tenkei-reach-"));
const expected = [
  { id: "reach.empty", seed: "42", path: "0", unit: "random seed: insert" },
  { id: "reach.drawn", seed: "42", path: "1", unit: "fixed seed 7: insert" },
  { id: "reach.fixed", seed: "7", path: "0", unit: "fixed seed 7: insert" },
];
const replayUnit = "random seed: insert";

function execute(engine, selection = {}) {
  const report = join(directory, engine + "-" + (selection.ORACLE_PROPERTY ?? "broad") + ".json");
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", "reach.test.mjs",
    "--reporter=default", "--reporter=json", "--outputFile.json=" + report], {
    cwd: import.meta.dirname, encoding: "utf8", timeout: 30000,
    env: { ...env, ENGINE: engine, ORACLE_SEED: "42", NO_COLOR: "1", ...selection },
  });
  const output = child.stdout + child.stderr;
  assert.equal(child.status, 1, child.error?.message ?? output);
  assert.match(output, /did not enter nonempty/);
  const tests = JSON.parse(readFileSync(report)).testResults[0].assertionResults;
  const passed = tests.filter(t => t.status === "passed");
  if (selection.ORACLE_PROPERTY) assert.equal(passed.length, 0);
  else {
    assert.ok(passed.some(t => t.fullName.startsWith("reach.populated")));
    assert.ok(passed.some(t => t.fullName === (engine === "tenkei" ? "reach.savedPresent" : "reach.savedPresent fixed history: target")));
  }
  return tests.filter(t => t.status === "failed");
}

function command(engine, failures, { id, unit, seed, path }) {
  const name = engine === "tenkei" ? id : id + " " + unit;
  const message = failures.find(t => t.fullName === name)?.failureMessages[0];
  assert.ok(message, "Missing failure for " + name);
  if (engine === "tenkei") assert.match(message, /^OracleModelError:/);
  const line = message.split("\n").find(line => line.startsWith("Replay: "));
  assert.ok(line, message);
  const parameters = Object.fromEntries(Array.from(
    line.matchAll(/(ORACLE_\w+)=(?:'([^']*)'|"([^"]*)"|(\S+))/g),
    ([, key, single, double, bare]) => [key, single ?? double ?? bare],
  ));
  assert.deepEqual(parameters, { ORACLE_PROPERTY: id, ORACLE_SEED: seed, ORACLE_PATH: path, ORACLE_UNIT: replayUnit });
  return parameters;
}

try {
  for (const engine of ["tanstack", "tenkei"]) {
    const failures = execute(engine);
    assert.equal(failures.length, engine === "tanstack" ? 5 : 4);
    const name = engine === "tanstack" ? "reach.savedMissing fixed history: target" : "reach.savedMissing";
    const message = failures.find(t => t.fullName === name)?.failureMessages[0];
    assert.match(message, /did not enter nonempty/);
    if (engine === "tenkei") {
      const replay = execute(engine, {
        ORACLE_PROPERTY: "reach.savedMissing", ORACLE_PATH: "1", ORACLE_UNIT: "fixed history: target",
      });
      assert.equal(replay.length, 1);
      assert.equal(replay[0].fullName, name);
      assert.match(replay[0].failureMessages[0], /^OracleModelError: .*did not enter nonempty/);
    }
    for (const example of expected) {
      const selection = command(engine, failures, example);
      const replay = execute(engine, selection);
      assert.equal(replay.length, 1);
      command(engine, replay, { ...example, unit: replayUnit });
    }
    if (engine === "tanstack") command(engine, failures, { ...expected[1], unit: replayUnit });
  }
} finally {
  rmSync(directory, { recursive: true, force: true });
}
