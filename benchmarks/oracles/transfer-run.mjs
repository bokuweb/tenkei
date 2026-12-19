import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";
import { scenarios } from "./transfer.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "transfer-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = ".generated/transfer.json";
const engines = ["tanstack", "tenkei"];
const report = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  runs: 32, cases: {}, timings: [],
};

function execute(engine, selection) {
  rmSync(log, { force: true });
  const { tests, ms } = run(engine, "transfer.test.mjs", false, { ...selection, TRANSFER_LOG: log });
  const { checks, samples, suiteMs } = JSON.parse(readFileSync(log));
  const failures = tests.filter(t => t.status === "failed");
  assert.equal(failures.length, selection.ORACLE_PATH ? 1 : 2);
  const commands = {};
  for (const failure of failures) {
    const message = failure.failureMessages[0];
    const line = message.split("\n").find(s => s.startsWith("Replay: "));
    assert.ok(line, message);
    const command = Object.fromEntries(Array.from(line.matchAll(/(ORACLE_\w+)=(?:'([^']*)'|(\S+))/g),
      ([, key, quoted, bare]) => [key, quoted ?? bare]));
    assert.equal(failure.fullName, command.ORACLE_PROPERTY + (engine === "tenkei" ? "" : " random seed: generated"));
    commands[command.ORACLE_PROPERTY] = command;
  }
  return { commands, checks, time: { ms, suiteMs, ...(engine === "tenkei" && { samples }), drivers: Object.values(checks).flat().length } };
}

function reference(scenario, seed) {
  const params = { seed, numRuns: report.runs };
  const old = [];
  const result = fc.check(fc.property(scenario.inputs, history => {
    old.push(history);
    return !scenario.fails(history);
  }), params);
  assert.ok(result.failed && result.numShrinks >= 2);
  return {
    old, fixed: fc.sample(scenario.inputs, params), first: result.numRuns,
    reduced: result.counterexample[0], path: result.counterexamplePath,
  };
}

function verify(engine, trial, seed, references) {
  const observations = {};
  for (const [name, scenario] of Object.entries(scenarios)) {
    const ref = references[name];
    const id = "old." + name;
    assert.deepEqual(trial.commands[id], {
      ORACLE_PROPERTY: id, ORACLE_UNIT: "random seed: generated", ORACLE_SEED: String(seed), ORACLE_PATH: ref.path,
    });
    for (const version of ["old", "fixed"]) {
      const rows = trial.checks[version + "." + name].slice();
      if (engine === "tanstack") {
        const repeats = rows.splice(-6);
        for (let i = 0; i < 6; i += 2) assert.deepEqual(repeats[i], repeats[i + 1]);
      } else if (version === "fixed" || ref.first > 1) {
        assert.deepEqual(rows[0], rows[1]);
        rows.splice(1, 1);
      }
      assert.deepEqual(rows.map(row => row.history), ref[version]);
      for (const { history, value } of rows) {
        assert.equal(value !== scenario.expected(history), version === "old" && scenario.fails(history));
      }
      observations[version + "." + name] = rows;
    }
  }
  return observations;
}

for (const seed of [1, 42, 20261108]) {
  const references = Object.fromEntries(Object.entries(scenarios).map(([name, s]) => [name, reference(s, seed)]));
  const cases = report.cases[seed] = {};
  let baseline;
  for (const order of [engines, engines.toReversed()]) {
    const trials = {};
    const timing = { seed, order };
    for (const engine of order) {
      const trial = trials[engine] = execute(engine, { ORACLE_SEED: String(seed) });
      const observed = verify(engine, trial, seed, references);
      baseline ??= observed;
      assert.deepEqual(observed, baseline);
      timing[engine] = trial.time;
    }
    report.timings.push(timing);
    if (order !== engines) continue;
    for (const [name, ref] of Object.entries(references)) {
      const id = "old." + name;
      const rows = baseline[id];
      const reduced = rows.findLast(row => scenarios[name].fails(row.history));
      assert.deepEqual(reduced.history, ref.reduced);
      const replay = {};
      for (const engine of engines) {
        const other = engine === "tenkei" ? "tanstack" : "tenkei";
        const command = trials[other].commands[id];
        const result = execute(engine, command);
        assert.deepEqual(result.commands[id], command);
        assert.deepEqual(result.checks[id], [reduced]);
        assert.equal(result.time.drivers, 1);
        replay[engine] = result.time;
      }
      cases[name] = {
        first: ref.first, original: rows[ref.first - 1], path: ref.path, reduced,
        shrinkAttempts: rows.length - ref.first, replay,
      };
    }
  }
  console.log(seed, Object.values(cases).map(t => t.path));
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
