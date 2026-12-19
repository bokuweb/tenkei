import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? "target/oracles/order-drift.json");
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/order-drift.json");
const results = [];
for (const shape of ["records", "nested"]) {
  for (const engine of ["tanstack", "baseline", "tenkei"]) {
    rmSync(log, { force: true });
    const { tests } = run(engine, "nested.test.mjs", true, {
      REQUEST_COUNT: "255", REQUEST_RUNS: "32", REQUEST_ID: "months", REQUEST_SHAPE: shape,
      REQUEST_COPY: "readonly", REQUEST_SWAP: "drift", REQUEST_LOG: log, ORACLE_SEED: "42",
    });
    const { calls, checks, swaps, actual, expected } = JSON.parse(readFileSync(log));
    assert.equal(actual, 255 * 2628000000);
    assert.equal(expected, actual);
    assert.equal(swaps, checks);
    const failures = tests.filter(t => t.status === "failed");
    const detected = failures.length > 0;
    if (engine === "tanstack") {
      assert.deepEqual([calls, checks, failures.length], [38, 32, 0]);
    } else {
      assert.deepEqual([calls, checks, failures.length], [2, 2, 1]);
      assert.match(failures[0].failureMessages[0], /was nondeterministic in plan/);
    }
    results.push({ shape, engine, calls, checks, swaps, actual, expected, detected });
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
