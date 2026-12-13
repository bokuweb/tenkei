import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, sep } from "node:path";

const full = process.argv.includes("--full");
const seed = "42";
const laws = JSON.parse(readFileSync("laws.json", "utf8"));
assert.ok(Array.isArray(laws) && laws.length > 0, "Law manifest must list at least one registration");
const byLaw = (a, b) => a.id.localeCompare(b.id) || a.file.localeCompare(b.file);
laws.sort(byLaw);
const env = { ...process.env };
for (const key of Object.keys(env)) {
  if (key.startsWith("ORACLE_")) delete env[key];
}
delete env.TENKEI_RUST;
delete env.TENKEI_RECORD_DIR;

function run(script, args = [], environment = env) {
  execFileSync(process.execPath, [process.env.npm_execpath, "run", script, ...args], {
    env: environment, stdio: "inherit",
  });
}

function verifyLaws(script) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-laws-"));
  try {
    const manifest = join(dir, "registrations.jsonl");
    writeFileSync(manifest, "");
    run(script, [], { ...env, ORACLE_SEED: seed, ORACLE_MANIFEST: manifest });
    const actual = readFileSync(manifest, "utf8").split("\n").filter(Boolean).map(line => {
      const law = JSON.parse(line);
      return { ...law, file: relative(process.cwd(), law.file).split(sep).join("/") };
    });
    assert.deepEqual(actual.sort(byLaw), laws, `Law manifest mismatch during npm run ${script}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

if (full) {
  run("verify:model");
  env.TENKEI_QUINT = "live";
}
run("lint");
verifyLaws("test");
run("gaps", ["--", "--seed", seed]);

const report = JSON.parse(readFileSync("gaps/results.json", "utf8"));
assert.equal(report.options.seed, seed);
assert.equal(report.provisional, false);
assert.deepEqual(report.nondeterministic, []);
assert.deepEqual(report.excluded, []);
for (const file of new Set(laws.map(law => law.file))) {
  assert.ok(report.baseline.some(test => test.file === file &&
    test.passed > 0 && test.failed === 0 && test.skipped === 0 && test.replays),
    `Missing or incomplete baseline for ${file}`);
}
assert.ok(report.results.length > 0, "No mutations tested");
for (const result of report.results) {
  assert.equal(result.outcome, "killed", `Gap at ${result.id}. See gaps/summary.md`);
  assert.ok(result.laws.length > 0, `No law detected ${result.id}`);
}
console.log(`Seed ${seed} passed. Laws detected all ${report.results.length} mutations.`);
if (full) verifyLaws("prove");
