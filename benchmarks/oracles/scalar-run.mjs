import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync } from "node:fs";
import { resolve } from "node:path";
import { run } from "./runner.mjs";

process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/scalar-errors.json");
const engines = ["tanstack", "tenkei"];
if (process.argv[2] === "--baseline") engines.push("baseline");
for (const engine of engines) {
  for (const mode of ["snapshot", "depth", "driver"]) {
    rmSync(log, { force: true });
    const { tests } = run(engine, "scalar.test.mjs", false, {
      ORACLE_PROPERTY: "publication", ORACLE_SEED: "1", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated",
      SCALAR_MODE: mode, SCALAR_LOG: log,
    });
    const active = tests.filter(t => t.status !== "skipped");
    assert.equal(active.length, 4);
    for (const title of ["foreign realm", "scalar pairs", "deep comparison"]) {
      const test = active.find(t => t.title === title);
      if (engine === "baseline" && title === "deep comparison") {
        assert.match(test.failureMessages[0], /Maximum call stack size exceeded/);
      } else assert.equal(test.status, "passed", test.failureMessages.join("\n"));
    }
    const publication = active.find(t => t.fullName.startsWith("publication"));
    const causes = JSON.parse(readFileSync(log));
    assert.equal(publication.status, mode === "snapshot" ? "passed" : "failed");
    if (mode === "snapshot") assert.deepEqual(causes, []);
    else if (mode === "driver") {
      assert.deepEqual(causes.at(-1), ["RangeError", "invalid quantity"]);
      if (engine !== "tanstack") assert.equal(causes[0][0], "OracleViolation");
    } else {
      assert.equal(causes.at(-1)[0], "RangeError");
      if (engine === "baseline") assert.equal(causes[0][0], "OracleViolation");
      else {
        assert.match(causes.at(-2)[1], /encoding limit/);
        assert.ok(!causes.some(([name]) => name === "OracleViolation"));
      }
    }
    console.log(engine, mode, "verified");
  }
}
