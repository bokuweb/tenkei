import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { cases, observe, subjects } from "./subjects.mjs";

const output = resolve(process.argv[2] ?? join(import.meta.dirname, "prefix-results.json"));
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
const directory = mkdtempSync(join(tmpdir(), "tenkei-prefix-"));
const log = join(directory, "drivers");
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
  !/^(ORACLE|FIXTURE_ORACLE|OTHER_ORACLE|TENKEI)_/.test(key) && !key.endsWith("_PROPERTY")));
const engines = ["tanstack", "tenkei"];
const project = "FIXTURE_ORACLE";
const other = "OTHER_ORACLE";
const results = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  selection: {}, replays: {},
};

function variables(prefix, name) {
  return {
    [prefix + "_PROPERTY"]: "regression." + name, [prefix + "_SEED"]: "42",
    [prefix + "_PATH"]: "0", [prefix + "_UNIT"]: "random seed: generated",
  };
}

function run(engine, name, version, extra = {}, chosen, configured = project) {
  const local = engine === "tenkei";
  const args = local ? ["../../npm/cli.js", "oracle-replay"]
    : ["node_modules/@tanstack/oracles/oracle-replay/index.mjs", "--config", "vitest.config.mjs"];
  if (chosen) args.push("--env-prefix", chosen);
  args.push("prefix.test.mjs");
  if (!local) args.push("-t", "^regression\\." + name + "(?: | > )random seed: generated$");
  writeFileSync(log, "");
  const start = performance.now();
  const child = spawnSync(process.execPath, args, {
    encoding: "utf8", timeout: 30000,
    env: { ...env, ENGINE: engine, PROJECT_PREFIX: configured, VERSION: version, DRIVER_LOG: log,
      NO_COLOR: "1", ...variables(configured, name), ...extra },
  });
  const ms = Math.round(performance.now() - start);
  assert.ifError(child.error);
  assert.equal(child.signal, null);
  const drivers = readFileSync(log, "utf8").split("\n").filter(Boolean).map(line => JSON.parse(line));
  return { status: child.status, drivers, ms, text: child.stdout + child.stderr };
}

try {
  const competing = variables(other, "months");
  for (const engine of engines) {
    const selection = results.selection[engine] = {};
    for (const [label, extra, chosen, configured] of [
      ["ambiguous", competing], ["explicit", competing, project], ["single", {}],
      ["partial", { OTHER_ORACLE_PROPERTY: "x" }], ["defaultConflict", competing, undefined, "ORACLE"],
      ["wrongProject", variables(other, "partial"), other],
    ]) {
      const { status, drivers, text } = run(engine, "partial", "fixed", extra, chosen, configured);
      selection[label] = { status, drivers };
      console.log(engine, label, status, drivers.length);
      if (label === "wrongProject") {
        assert.equal(status, 1, text);
        assert.match(text, engine === "tenkei" ? /prefix mismatch/i : /never ran/);
        assert.deepEqual(drivers, engine === "tenkei" ? [] : [{ input: "partial", value: cases.partial.expected }]);
      } else if (label === "ambiguous" || label === "defaultConflict") {
        assert.equal(status, 2, text);
        assert.match(text, /--env-prefix/);
        assert.deepEqual(drivers, []);
      } else {
        assert.equal(status, 0, text);
        assert.deepEqual(drivers, [{ input: "partial", value: cases.partial.expected }]);
      }
    }
  }
  for (const [name, example] of Object.entries(cases)) {
    const replay = results.replays[name] = {};
    for (const [version, subject] of Object.entries(subjects)) {
      const actual = await observe(example, subject);
      const value = Number.isNaN(actual) ? "NaN" : actual;
      const violated = version === "old" && name !== "rounded";
      assert.equal(actual !== example.expected, violated);
      const record = replay[version] = { value, violated, tanstack: [], tenkei: [] };
      for (let i = 0; i < 6; i++) {
        for (const engine of i % 2 ? engines.toReversed() : engines) {
          const trial = run(engine, name, version, competing, project);
          assert.equal(trial.status, Number(violated), trial.text);
          assert.deepEqual(trial.drivers, [{ input: name, value }]);
          if (violated) assert.match(trial.text, engine === "tenkei" ? /OracleViolation/ : /property failed: regression\./);
          record[engine].push(trial.ms);
        }
      }
    }
    console.log(name, "verified");
  }
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
} finally {
  rmSync(directory, { recursive: true, force: true });
}
