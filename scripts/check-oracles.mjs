#!/usr/bin/env node
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("../", import.meta.url)));
const config = ["--config", "vitest.oracle.config.ts"];
const source = "examples/todo.ts";
const owner = "examples/todo.oracle.test.ts";
const compatibility = "examples/oracles/compat.test.ts";
const seed = "42";
const root = resolve(process.env.CARGO_TARGET_DIR ?? "target", "oracles");
mkdirSync(root, { recursive: true });
const directory = mkdtempSync(resolve(root, "check-"));
console.log(`Oracle reports: ${directory}`);

function run(program, args, env = {}) {
  execFileSync(program, args, { stdio: "inherit", env: { ...process.env, ...env } });
}

function checkGaps(name) {
  const out = resolve(directory, name);
  run("node_modules/.bin/oracle-gaps", [
    "--package", ".", ...config, "--source", source, "--no-store",
    "--contexts", "1", "--seed", seed, "--out", out,
  ]);
  const report = JSON.parse(readFileSync(resolve(out, "results.json"), "utf8"));
  assert.equal(report.provisional, false);
  assert.deepEqual(report.excluded, []);
  assert.deepEqual(report.nondeterministic, []);
  assert.ok(report.baseline.some(test => test.file === owner && test.passed > 0 && test.failed === 0));
  assert.ok(report.results.length > 0);
  const verdicts = new Map();
  for (const result of report.results) {
    assert.equal(result.source, source);
    assert.equal(result.outcome, "killed", `Unexpected gap: ${result.id}. See ${out}/summary.md`);
    assert.ok(result.laws.length > 0);
    assert.ok(!verdicts.has(result.key), `Duplicate key ${result.key}`);
    verdicts.set(result.key, [...result.laws].sort());
  }
  return verdicts;
}

run("./scripts/build-wasm.sh", []);
run("node_modules/.bin/eslint", [source, owner, compatibility]);
run("node_modules/.bin/tsc", [
  "--noEmit", "--target", "ES2022", "--lib", "ES2022,DOM", "--module", "NodeNext",
  "--allowImportingTsExtensions", "--strict", "--skipLibCheck", "--types", "node", owner, compatibility,
]);
run("node_modules/.bin/vitest", ["run", ...config], { ORACLE_SEED: seed });
run("node_modules/.bin/oracle-replay", [owner, ...config], {
  ORACLE_SEED: seed, ORACLE_PATH: "0",
  ORACLE_PROPERTY: "todo.remove_target", ORACLE_UNIT: "random seed: generated",
});
const first = checkGaps("first");
const second = checkGaps("repeat");
assert.deepEqual(second, first, "Mutants or rejecting laws changed with the same seed");
const workOnly = [...first.values()].filter(laws => laws.every(law => law === "work bound")).length;
console.log(`${first.size} repeatable detections, including ${workOnly} by work bound alone.`);
