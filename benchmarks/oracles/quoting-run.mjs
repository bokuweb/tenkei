import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("ORACLE_")));
const directory = mkdtempSync(join(tmpdir(), "tenkei-quoting-"));
const cases = { space: "two words", apostrophe: "author's batch", dollar: "cost $PRICE" };

function execute(engine, selection = {}) {
  const report = join(directory, engine + "-" + (selection.ORACLE_PROPERTY ?? "broad") + ".json");
  const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", "quoting.test.mjs",
    "--reporter=json", "--outputFile=" + report], {
    cwd: import.meta.dirname, encoding: "utf8", timeout: 30000,
    env: { ...env, ENGINE: engine, ORACLE_SEED: "42", ...selection },
  });
  assert.equal(child.status, 1, child.error?.message ?? child.stderr);
  const tests = JSON.parse(readFileSync(report)).testResults[0].assertionResults;
  if (selection.ORACLE_PROPERTY) assert.ok(tests.every(t => t.status !== "passed"));
  return tests.filter(t => t.status === "failed");
}

function readSelection(message) {
  const line = message.split("\n").find(text => text.startsWith("Replay: "));
  assert.ok(line, message);
  const assignments = line.slice("Replay: ".length).split(/ (?:npx|pnpm|yarn) /)[0];
  assert.match(assignments, /^(?:ORACLE_(?:PROPERTY|SEED|PATH)=['"\w.]+ ){3}ORACLE_UNIT=['"\w :$\\]+$/);
  const shell = spawnSync("/bin/sh", ["-c", assignments + " env"], {
    encoding: "utf8", env: { PATH: "/usr/bin:/bin", PRICE: "42" },
  });
  assert.equal(shell.status, 0, shell.stderr);
  return Object.fromEntries(shell.stdout.split("\n").filter(s => s.startsWith("ORACLE_")).map(s => s.split("=")));
}

try {
  for (const engine of ["tanstack", "tenkei"]) {
    const failures = execute(engine);
    assert.equal(failures.length, Object.keys(cases).length);
    for (const [key, label] of Object.entries(cases)) {
      const id = "quote." + key;
      const unit = "random seed: " + label;
      const name = engine === "tenkei" ? id : id + " " + unit;
      const failure = failures.find(t => t.fullName === name);
      assert.ok(failure, name);
      const selection = readSelection(failure.failureMessages[0]);
      assert.deepEqual(selection, { ORACLE_PROPERTY: id, ORACLE_UNIT: unit, ORACLE_PATH: "0", ORACLE_SEED: "42" });
      const replay = execute(engine, selection);
      assert.deepEqual(replay.map(t => t.fullName), [name]);
      assert.deepEqual(readSelection(replay[0].failureMessages[0]), selection);
      console.log(engine, id, "replayed");
    }
  }
} finally {
  rmSync(directory, { recursive: true, force: true });
}
