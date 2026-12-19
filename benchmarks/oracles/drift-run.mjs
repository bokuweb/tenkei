import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";
import { scenarios } from "./transfer.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "drift-results.json"));
process.chdir(import.meta.dirname);
const reference = JSON.parse(readFileSync("transfer-results.json"));
const report = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies, trials: [],
};
mkdirSync(".generated", { recursive: true });
const directory = mkdtempSync(resolve(".generated/drift-"));
const file = "transfer.test.mjs";
const log = join(directory, "drivers.json");

function save(seed) {
  const path = join(directory, seed);
  const { tests } = run("tenkei", file, false, {
    ORACLE_SEED: seed, TRANSFER_LOG: log, TENKEI_SAVE_FAILURES: path,
  });
  const failures = tests.filter(t => t.status === "failed");
  assert.equal(failures.length, 2);
  const saved = {};
  for (const entry of readdirSync(path)) {
    const source = join(path, entry);
    const item = JSON.parse(readFileSync(source));
    const name = item.property.slice(4);
    const expected = reference.cases[seed][name];
    assert.equal(item.file, file);
    assert.deepEqual(item.original, expected.original.history);
    assert.deepEqual(item.reduced, expected.reduced.history);
    const failure = failures.find(t => t.fullName === item.property);
    assert.equal(failure.failureMessages[0].match(/ORACLE_PATH=([\d:]+)/)?.[1], expected.path);
    saved[name] = source;
  }
  return saved;
}

function replay(engine, name, seed, mode, fixed, source, input) {
  const id = "old." + name;
  const original = reference.cases[seed][name];
  const guarded = mode === "guard" || mode === "guardChanged";
  const changed = mode === "changed" || mode === "guardChanged";
  const reject = guarded && changed;
  const direct = mode === "constant" || mode === "input";
  const scenario = scenarios[name];
  const path = direct ? "0" : original.path;
  const histories = direct ? [input ?? original.reduced.history] : fc.sample(scenario.inputs, {
    seed: Number(seed), path, numRuns: engine === "tanstack" ? 32 : 1,
  });
  const expected = [];
  let violation = false;
  if (!reject) {
    for (let history of histories) {
      if (changed) history = name === "months" ? [0] : history.map(key => key === false ? true : key === true ? false : key);
      if (mode === "single" && history.length === 1 && history[0] === false) history = [true];
      violation = !fixed && scenario.fails(history);
      const value = violation ? original.reduced.value : scenario.expected(history);
      expected.push({ history, value });
      if (violation) break;
    }
  }
  rmSync(log, { force: true });
  const { tests, ms } = run(engine, file, fixed, {
    ORACLE_SEED: seed, ORACLE_UNIT: "random seed: generated", ORACLE_PROPERTY: id,
    ORACLE_PATH: path,
    TRANSFER_LOG: log, TRANSFER_CHANGE: mode === "single" ? "single" : changed ? "1" : "0",
    ...(input && { TRANSFER_INPUT: JSON.stringify(input) }),
    ...(guarded && { TENKEI_EXPECT_CASE: source }),
    ...(mode === "constant" && { TRANSFER_CASE: source }),
  });
  const { checks, suiteMs } = JSON.parse(readFileSync(log));
  const active = tests.filter(t => t.status !== "skipped");
  assert.equal(active.length, 1);
  const [test] = active;
  assert.equal(test.fullName, engine === "tenkei" ? id : id + " random seed: generated");
  assert.equal(test.status, reject || violation ? "failed" : "passed", test.failureMessages.join("\n"));
  if (reject) assert.match(test.failureMessages[0], /^OracleModelError: Replay input mismatch/);
  if (violation) assert.match(test.failureMessages[0], engine === "tenkei" ? /^OracleViolation:/ : /Property failed after [12] tests/);
  const drivers = Object.values(checks).flat();
  assert.deepEqual(drivers, expected);
  assert.equal(checks[id].length, drivers.length);
  return { ms, suiteMs, status: reject ? "mismatch" : violation ? "violation" : "pass", drivers };
}

try {
  let index = 0;
  for (const seed of Object.keys(reference.cases)) {
    const saved = save(seed);
    for (const name of Object.keys(scenarios)) {
      const engines = index++ % 2 ? ["tenkei", "tanstack"] : ["tanstack", "tenkei"];
      for (const fixed of [false, true]) {
        const trial = { seed, name, fixed, path: reference.cases[seed][name].path };
        for (const mode of ["original", "changed", "constant", "guard", "guardChanged"]) {
          trial[mode] = {};
          for (const engine of engines) {
            if (engine === "tanstack" && mode.startsWith("guard")) continue;
            trial[mode][engine] = replay(engine, name, seed, mode, fixed, saved[name]);
          }
        }
        if (name === "filter" && !fixed) {
          trial.single = {};
          trial.pair = {};
          for (const engine of engines) trial.single[engine] = replay(engine, name, seed, "single", fixed, saved[name]);
          const pair = trial.single.tanstack.drivers.slice(0, 2);
          assert.equal(pair.length, 2);
          for (const engine of engines) {
            trial.pair[engine] = pair.map(({ history }) => replay(engine, name, seed, "input", fixed, saved[name], history));
            assert.deepEqual(trial.pair[engine].flatMap(t => t.drivers), pair);
          }
        }
        report.trials.push(trial);
      }
      console.log(seed, name, "verified");
    }
  }
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
} finally {
  rmSync(directory, { recursive: true, force: true });
}
