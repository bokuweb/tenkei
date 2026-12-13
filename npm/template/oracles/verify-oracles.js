import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const full = process.argv.includes("--full");
const seed = "42";
const env = { ...process.env };
for (const key of Object.keys(env)) {
  if (key.startsWith("ORACLE_")) delete env[key];
}
delete env.TENKEI_RUST;
delete env.TENKEI_RECORD_DIR;

function run(...args) {
  execFileSync(process.execPath, [process.env.npm_execpath, "run", ...args], { env, stdio: "inherit" });
}

if (full) run("verify:model");
run("lint");
env.ORACLE_SEED = seed;
run("test");
delete env.ORACLE_SEED;
run("gaps", "--", "--seed", seed);

const report = JSON.parse(readFileSync("gaps/results.json", "utf8"));
assert.equal(report.options.seed, seed);
assert.equal(report.provisional, false);
assert.deepEqual(report.nondeterministic, []);
assert.deepEqual(report.excluded, []);
assert.ok(report.baseline.some(test => test.file === "stock.oracle.test.js" &&
  test.passed > 0 && test.failed === 0 && test.replays));
assert.ok(report.results.length > 0, "No mutations tested");
for (const result of report.results) {
  assert.equal(result.outcome, "killed", `Gap at ${result.id}. See gaps/summary.md`);
  assert.ok(result.laws.length > 0, `No law detected ${result.id}`);
}
console.log(`Seed ${seed} passed. Laws detected all ${report.results.length} mutations.`);
if (full) {
  env.ORACLE_SEED = seed;
  run("prove");
}
