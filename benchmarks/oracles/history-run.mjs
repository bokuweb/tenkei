import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "history-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/history.json");
const engines = ["tanstack", "tenkei"];
if (process.argv[3] === "--baseline") engines.push("baseline");
const { dayold, dayfixed, "@tanstack/oracles": tanstack, "fast-check": fastCheck, vitest } =
  JSON.parse(readFileSync("package.json")).dependencies;
const report = { node: process.version, dayold, dayfixed, tanstack, fastCheck, vitest, trials: [] };

for (const id of ["months", "partial"]) {
  const expected = id === "months" ? [0, 2628000000, 5256000000] : [0, 60000, 120000];
  const broken = id === "months" ? [0, 2592000000, 5184000000] : ["NaN", "NaN", "NaN"];
  for (const fixed of [false, true]) {
    for (const mode of ["copy", "consume", "resolve", "length"]) {
      for (const engine of engines) {
        rmSync(log, { force: true });
        console.log(id, fixed, mode, engine);
        const { tests } = run(engine, "history.test.mjs", fixed, {
          ORACLE_PROPERTY: id, ORACLE_SEED: "42", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated",
          HISTORY_MODE: mode, HISTORY_LOG: log,
        });
        const active = tests.filter(t => t.status !== "skipped");
        assert.equal(active.length, 1);
        const [test] = active;
        assert.equal(test.fullName, engine === "tanstack" ? id + " random seed: generated" : id);
        const record = JSON.parse(readFileSync(log));
        assert.equal(record.calls, 1);
        assert.equal(record.checks, 1);
        assert.deepEqual(record.input, [0, 1, 2]);
        assert.deepEqual(record.actual, fixed ? expected : broken);
        const consumed = engine === "tanstack" && mode !== "copy";
        assert.deepEqual(record.expected, consumed ? [] : expected);
        const failure = consumed ? (mode === "length" ? "count" : undefined) : (fixed ? undefined : "elapsed");
        assert.equal(record.failure, failure);
        assert.equal(test.status, failure ? "failed" : "passed", test.failureMessages.join("\n"));
        if (failure) assert.match(test.failureMessages[0], /ORACLE_PATH=0\b/);
        report.trials.push({ id, fixed, mode, engine, ...record, status: test.status });
      }
    }
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
console.log(report.trials.length, "history checks verified");
