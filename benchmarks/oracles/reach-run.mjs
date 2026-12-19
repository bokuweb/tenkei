import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("ORACLE_")));
const directory = mkdtempSync(join(tmpdir(), "tenkei-reach-"));
try {
  for (const engine of ["tanstack", "tenkei"]) {
    for (const replay of [false, true]) {
      const report = join(directory, engine + "-" + replay + ".json");
      const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", "reach.test.mjs",
        "--reporter=default", "--reporter=json", "--outputFile.json=" + report], {
        cwd: import.meta.dirname, encoding: "utf8", timeout: 30000,
        env: {
          ...env, ENGINE: engine, ORACLE_SEED: "42", NO_COLOR: "1",
          ...(replay && { ORACLE_PROPERTY: "reach.empty", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: insert" }),
        },
      });
      const output = child.stdout + child.stderr;
      assert.equal(child.status, 1, child.error?.message ?? output);
      const tests = JSON.parse(readFileSync(report)).testResults[0].assertionResults;
      const failed = tests.filter(t => t.status === "failed");
      assert.equal(failed.length, 1, output);
      assert.equal(failed[0].fullName, engine === "tenkei" ? "reach.empty" : "reach.empty random seed: insert");
      const message = failed[0].failureMessages[0];
      assert.match(output, /did not enter nonempty/);
      if (engine === "tenkei") assert.match(message, /^OracleModelError:/);
      assert.match(message, /ORACLE_PROPERTY=['"]?reach\.empty/);
      assert.match(message, /ORACLE_SEED=42\b/);
      assert.match(message, /ORACLE_PATH=0\s/);
      assert.match(message, /ORACLE_UNIT=['"]random seed: insert['"]/);
      const passed = tests.filter(t => t.status === "passed");
      if (replay) assert.equal(passed.length, 0);
      else assert.ok(passed.some(t => t.fullName.startsWith("reach.populated")));
    }
  }
} finally {
  rmSync(directory, { recursive: true, force: true });
}
