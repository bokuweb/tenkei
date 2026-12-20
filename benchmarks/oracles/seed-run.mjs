import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import fc from "fast-check";
import { scenarios } from "./transfer.mjs";

const output = resolve(process.argv[2] ?? join(import.meta.dirname, "seed-results.json"));
const seeds = [Number.MIN_SAFE_INTEGER, -2147483649, -2147483648, -1, 0, 2147483647, 2147483648, 4294967295, Number.MAX_SAFE_INTEGER];
const engines = ["tanstack", "tenkei"];
const unit = "random seed: generated";
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(ORACLE_|TENKEI_|TRANSFER_|SIBLING_LOG)/.test(key)));

function run(engine, selection) {
  const dir = mkdtempSync(join(tmpdir(), "seed-"));
  try {
    const report = join(dir, "vitest.json");
    const log = join(dir, "checks.json");
    const witness = join(dir, "witness.jsonl");
    const child = spawnSync(process.execPath, ["node_modules/vitest/vitest.mjs", "run", "transfer.test.mjs",
      "--reporter=json", "--outputFile=" + report], {
      cwd: import.meta.dirname, encoding: "utf8", timeout: 30000,
      env: { ...env, ENGINE: engine, MEASURE_PACKAGE: "1", FIXED_ONLY: "0", TRANSFER_LOG: log,
        ...(selection.ORACLE_PATH && { ORACLE_REPLAY_WITNESS: witness }), ...selection },
    });
    assert.equal(child.status, 1, child.error?.message ?? child.stderr);
    const tests = JSON.parse(readFileSync(report)).testResults[0].assertionResults;
    const failures = tests.filter(t => t.status === "failed");
    assert.equal(failures.length, selection.ORACLE_PATH ? 1 : 2);
    const commands = {};
    for (const failure of failures) {
      const line = failure.failureMessages[0].split("\n").find(s => s.startsWith("Replay: "));
      assert.ok(line, failure.failureMessages[0]);
      const command = Object.fromEntries(Array.from(line.matchAll(/(ORACLE_\w+)=(?:'([^']*)'|(\S+))/g),
        ([, key, quoted, bare]) => [key, quoted ?? bare]));
      assert.equal(command.ORACLE_UNIT, unit);
      commands[command.ORACLE_PROPERTY] = command;
    }
    const { checks } = JSON.parse(readFileSync(log));
    return { commands, checks, witness: existsSync(witness) ? JSON.parse(readFileSync(witness)) : null };
  } finally {
    rmSync(dir, { recursive: true });
  }
}

const rows = [];
for (const seed of seeds) {
  const campaigns = Object.fromEntries(engines.map(engine => [engine, run(engine, { ORACLE_SEED: String(seed) })]));
  for (const [name, scenario] of Object.entries(scenarios)) {
    const id = "old." + name;
    const params = { seed, numRuns: 32 };
    const ref = fc.check(fc.property(scenario.inputs, h => !scenario.fails(h)), params);
    assert.ok(ref.failed && ref.numShrinks > 0);
    const path = ref.counterexamplePath;
    const reduced = ref.counterexample[0];
    const fixed = fc.sample(scenario.inputs, params);
    const row = { seed, id, fastCheckSeed: ref.seed, path, reduced };
    for (const source of engines) {
      const target = source === "tenkei" ? "tanstack" : "tenkei";
      const { commands, checks } = campaigns[source];
      const command = commands[id];
      assert.equal(command.ORACLE_PATH, path);
      const controls = checks["fixed." + name];
      assert.deepEqual(controls.slice(source === "tanstack" ? 0 : 1, source === "tanstack" ? 32 : 33).map(r => r.history), fixed);
      for (const r of controls) assert.equal(r.value, scenario.expected(r.history));
      const observations = source === "tanstack" ? checks[id].slice(0, -6) : checks[id];
      const failure = observations.findLast(r => scenario.fails(r.history));
      assert.deepEqual(failure.history, reduced);
      assert.notDeepEqual(failure.value, scenario.expected(reduced));
      const replay = run(target, command);
      assert.equal(replay.commands[id].ORACLE_PATH, path);
      assert.deepEqual(replay.checks[id], [failure]);
      assert.equal(Object.values(replay.checks).flat().length, 1);
      const emitted = Number(command.ORACLE_SEED);
      if (replay.witness) {
        const { file, ...record } = replay.witness;
        assert.deepEqual(record, { property: id, seed: emitted, path, numRuns: 1, failed: true });
      }
      row[source] = { emitted, replayedBy: target, drivers: 1, witnessed: Boolean(replay.witness) };
    }
    rows.push(row);
  }
}
const counts = Object.fromEntries(engines.map(e => [e, rows.filter(row => row[e].witnessed).length]));
const result = { node: process.version, fastCheck: fc.__version, runs: 32, perDirection: rows.length, witnessedBySource: counts, rows };
writeFileSync(output, JSON.stringify(result, null, 2) + "\n");
console.log(counts);
for (const engine of engines) {
  assert.equal(counts[engine], rows.length);
  for (const row of rows) assert.equal(row[engine].emitted, row.fastCheckSeed);
}
