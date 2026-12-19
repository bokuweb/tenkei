import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const report = resolve(process.argv[2] ?? join(import.meta.dirname, "selection-results.json"));
process.chdir(import.meta.dirname);
const engines = ["tanstack", "tenkei"];
const results = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  cases: {}, timingsMs: { tanstack: [], tenkei: [] },
};
mkdirSync(".generated", { recursive: true });
const cwd = mkdtempSync(resolve(".generated/selection-"));
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("ORACLE_")));
const log = join(cwd, "executions");
const id = "fixture.doubles";
const target = "target.test.mjs";
const renamed = "renamed.test.mjs";
const shadow = renamed + ".d/" + renamed;
const tenkei = resolve("../../npm/cli.js");
const core = pathToFileURL(resolve("../../npm/dist/npm/oracle-core.js")).href;
const replay = resolve("node_modules/@tanstack/oracles/oracle-replay/index.mjs");

function fixture(engine, file, property, broken = false) {
  const local = engine === "tenkei";
  const offset = broken === "nonzero" ? "Number(n !== 0)" : Number(broken);
  writeFileSync(join(cwd, file), `
import { appendFileSync } from "node:fs";
import fc from "fast-check";
import * as api from "${local ? core : "@tanstack/oracles"}";
${local ? "if (process.env.CUSTOM_PROPERTY) api.configureOracles({ envPrefix: 'CUSTOM' });" : ""}
const values = fc.integer({ min: 0, max: 100 });
const arbitrary = ${local ? "api.fastCheckCampaign(params => fc.sample(values, params))" : "values"};
api.oracleProperty({
  id: "${property}",
  law: { statement: "Double the value", authority: "arithmetic", limits: "One integer" },
  histories: { arbitrary, runs: 30, fixedSeeds: [] },
  model: n => n * 2,
  driver: (n, observe) => {
    appendFileSync(process.env.SELECTION_LOG, ${JSON.stringify(file + "\n")});
    observe("doubled", n * 2 + ${offset});
  },
  check: (_, trace, expected) => api.differs("doubled", "doubled", trace[0].value, expected) ?? api.pass,
});
`);
}

function run(engine, file, property, scenario, flags = [], variables = {}) {
  writeFileSync(log, "");
  const args = engine === "tenkei" ? [tenkei, "oracle-replay", ...flags, file]
    : [replay, "--config", "vitest.config.mjs", file, "-t", "^fixture\\.doubles(?: | > )random seed: generated$"];
  const start = performance.now();
  const child = spawnSync(process.execPath, args, {
    cwd, encoding: "utf8", timeout: 30000,
    env: {
      ...env, SELECTION_LOG: log, NO_COLOR: "1", ORACLE_PROPERTY: property, ORACLE_SEED: "42",
      ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated", ...variables,
    },
  });
  const ms = Math.round(performance.now() - start);
  assert.equal(child.error, undefined);
  assert.equal(child.signal, null);
  const output = child.stdout + child.stderr;
  const executions = readFileSync(log, "utf8").split("\n").filter(Boolean);
  executions.sort();
  if (scenario) results.cases[engine][scenario] = { status: child.status, executions };
  return { output, status: child.status, executions, ms };
}

try {
  mkdirSync(join(cwd, renamed + ".d"));
  writeFileSync(join(cwd, "vitest.config.mjs"), "export default { test: { include: ['**/*.test.mjs'] } }");
  for (const engine of engines) {
    results.cases[engine] = {};
    fixture(engine, target, id);
    fixture(engine, renamed, "fixture.other");
    fixture(engine, shadow, id);
    const local = engine === "tenkei";
    const correct = run(engine, target, id, "correct");
    assert.equal(correct.status, 0, correct.output);
    assert.deepEqual(correct.executions, [target]);
    for (const [file, property] of [[target, "fixture.dubles"], [renamed, id]]) {
      const miss = run(engine, file, property, file === target ? "typo" : "siblingOnly");
      assert.equal(miss.status, local ? 2 : 1, miss.output);
      assert.ok(miss.output.includes(`never ran: ${property} in ${file}, seed 42, path 0`), miss.output);
      assert.deepEqual(miss.executions, !local && file === renamed ? [shadow] : []);
    }
    for (const file of [renamed + ".d", "missing.test.mjs"]) {
      const invalid = run(engine, file, id, file.endsWith(".d") ? "directory" : "missing");
      assert.equal(invalid.status, 2, invalid.output);
      assert.match(invalid.output, /existing test file/);
      assert.deepEqual(invalid.executions, []);
    }
    fixture(engine, renamed, id);
    const both = run(engine, renamed, id, "bothPass");
    assert.equal(both.status, 0, both.output);
    const matched = local ? [renamed] : [renamed, shadow].sort();
    assert.deepEqual(both.executions, matched);
    fixture(engine, shadow, id, true);
    const unrelated = run(engine, renamed, id, "brokenSibling");
    assert.equal(unrelated.status, local ? 0 : 1, unrelated.output);
    assert.deepEqual(unrelated.executions, matched);
    if (!local) assert.match(unrelated.output, /ran fixture\.doubles .* but Vitest exited 1/);
    const broken = run(engine, shadow, id, "brokenTarget");
    assert.equal(broken.status, 1, broken.output);
    assert.deepEqual(broken.executions, [shadow]);
    assert.match(broken.output, local ? /OracleViolation/ : /property failed: fixture\.doubles/);
    console.log(engine, "passing target with broken sibling", unrelated.status, unrelated.executions);
  }
  const witness = join(cwd, "witness.jsonl");
  const selection = { ORACLE_PATH: "0:0", ORACLE_REPLAY_WITNESS: witness };
  const custom = run("tenkei", target, id, undefined, ["--root", "--env-prefix", "CUSTOM"], {
    CUSTOM_PROPERTY: id, CUSTOM_UNIT: "random seed: generated", CUSTOM_SEED: "42", CUSTOM_PATH: "2:0",
  });
  assert.equal(custom.status, 0, custom.output);
  assert.deepEqual(custom.executions, [target]);
  assert.match(custom.output, /with seed 42 and path 2\s/);
  const root = run("tenkei", target, id, undefined, ["--root"], { ORACLE_PATH: "1:1:0", ORACLE_REPLAY_WITNESS: witness });
  assert.equal(root.status, 0, root.output);
  assert.deepEqual(root.executions, [target]);
  assert.equal(JSON.parse(readFileSync(witness, "utf8")).path, "1");
  writeFileSync(witness, "");
  for (const variables of [
    {}, { ORACLE_PATH: "0:x" }, { ORACLE_PATH: "0:4294967296" },
    { ORACLE_PATH: "0:0", ORACLE_UNIT: "fixed seed: generated" },
    { ORACLE_PATH: "0:0", TENKEI_REPLAY_SIBLINGS: "1" }, { ORACLE_PATH: "0:0", TENKEI_EXPECT_CASE: "x" },
  ]) {
    const invalid = run("tenkei", target, id, undefined, ["--root"], variables);
    assert.equal(invalid.status, 2, invalid.output);
    assert.deepEqual(invalid.executions, []);
  }
  const expanded = run("tenkei", target, id, undefined, ["--siblings", "2"], selection);
  assert.equal(expanded.status, 0, expanded.output);
  assert.match(expanded.output, /checked 3 histories/);
  assert.deepEqual(expanded.executions, [target, target, target]);
  const recorded = JSON.parse(readFileSync(witness, "utf8"));
  assert.equal(recorded.path, "0:0");
  assert.equal(recorded.numRuns, 3);
  assert.equal(recorded.failed, false);
  const nextPath = expanded.output.match(/Next candidate: ORACLE_PATH=([\d:]+)/)?.[1];
  assert.equal(nextPath, "0:3");
  const resumed = run("tenkei", target, id, undefined, ["--siblings", "3"], { ORACLE_PATH: nextPath });
  assert.equal(resumed.status, 0, resumed.output);
  assert.deepEqual(resumed.executions, [target, target, target, target]);
  assert.doesNotMatch(resumed.output, /Next candidate/);

  for (const flags of [
    ["--siblings", "0"], ["--siblings", "1.5"], ["--siblings", "1", "--expect-case", "x"],
    ["--root", "--siblings", "1"], ["--expect-case", "x", "--root"], ["--root", "--root"],
  ]) {
    const invalid = run("tenkei", target, id, undefined, flags, selection);
    assert.equal(invalid.status, 2, invalid.output);
    assert.deepEqual(invalid.executions, []);
  }
  const invalidPath = run("tenkei", target, id, undefined, ["--siblings", "1"]);
  assert.equal(invalidPath.status, 1, invalidPath.output);
  assert.deepEqual(invalidPath.executions, []);
  fixture("tenkei", target, id, "nonzero");
  writeFileSync(witness, "");
  const exact = run("tenkei", target, id, undefined, [], { ORACLE_PATH: "0:0" });
  assert.equal(exact.status, 0, exact.output);
  assert.deepEqual(exact.executions, [target]);
  const original = run("tenkei", target, id, undefined, ["--root"], { ORACLE_PATH: "0:0" });
  assert.equal(original.status, 1, original.output);
  assert.deepEqual(original.executions, [target]);
  assert.match(original.output, /ORACLE_PATH=0(?![:0-9])/);
  const later = run("tenkei", target, id, undefined, ["--siblings", "2"], selection);
  assert.equal(later.status, 1, later.output);
  assert.deepEqual(later.executions, [target, target]);
  assert.match(later.output, /ORACLE_PATH=0:1\b/);
  assert.doesNotMatch(later.output, /Next candidate/);
  const failure = JSON.parse(readFileSync(witness, "utf8"));
  assert.equal(failure.path, "0:0");
  assert.equal(failure.numRuns, 2);
  assert.equal(failure.failed, true);
  fixture("tenkei", target, id, true);
  const failed = run("tenkei", target, id, undefined, ["--siblings", "2"], { ORACLE_PATH: "0:0" });
  assert.equal(failed.status, 1, failed.output);
  assert.deepEqual(failed.executions, [target]);
  assert.match(failed.output, /OracleViolation/);
  for (let i = 0; i < 6; i++) {
    for (const engine of i % 2 ? engines.toReversed() : engines) {
      const pair = {};
      for (const broken of i % 2 ? [true, false] : [false, true]) {
        fixture(engine, target, id, broken);
        const trial = run(engine, target, id);
        assert.equal(trial.status, Number(broken), trial.output);
        assert.deepEqual(trial.executions, [target]);
        if (broken) assert.match(trial.output, engine === "tenkei" ? /OracleViolation/ : /property failed: fixture\.doubles/);
        pair[broken ? "broken" : "passing"] = trial.ms;
      }
      results.timingsMs[engine].push(pair);
    }
  }
  mkdirSync(dirname(report), { recursive: true });
  writeFileSync(report, JSON.stringify(results, null, 2) + "\n");
} finally {
  rmSync(cwd, { recursive: true, force: true });
}
