import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
  !key.startsWith("TENKEI_") && !key.startsWith("ORACLE_") && !key.startsWith("VITEST_")));
env.npm_config_offline = "true";
env.NO_COLOR = "1";

test("replay the packed Vitest command and distinguish a repair from an unselected law", {
  skip: process.platform === "win32",
}, t => {
  mkdirSync(join(root, "target"), { recursive: true });
  const cwd = mkdtempSync(join(root, "target/replay-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  mkdirSync(join(cwd, ".git"));
  writeFileSync(join(cwd, "package.json"), '{"name":"replay-fixture","private":true,"type":"module"}');
  const archive = execFileSync("npm", ["pack", "--ignore-scripts", "--silent", "--pack-destination", cwd],
    { cwd: root, env, encoding: "utf8" }).trim();
  execFileSync("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", join(cwd, archive)], { cwd, env });
  const file = "bill's orders.test.ts";
  const id = "price.total";
  function law(broken, name = id) {
    writeFileSync(join(cwd, file), `
      import fc from "fast-check";
      import { oracleProperty, differs, pass } from "tenkei/oracles/vitest";
      oracleProperty({
        id: ${JSON.stringify(name)},
        law: { statement: "Two items cost twice the unit price", authority: "price list", limits: "0 through 100" },
        histories: { arbitrary: fc.integer({ min: 0, max: 100 }), runs: 30, fixedSeeds: [1] },
        model: n => n * 2,
        driver(n, observe) { observe("cost", n * 2 + (${broken} && n > 40 ? 1 : 0)); },
        check: (_, trace, expected) => differs("cost", "price.total", trace[0].value, expected) ?? pass
      });
    `);
  }
  function run(command, args, extra = {}) {
    const result = spawnSync(command, args, { cwd, env: { ...env, ...extra }, encoding: "utf8", timeout: 30000 });
    assert.ifError(result.error);
    return { output: result.stdout + result.stderr, status: result.status };
  }
  law(true);
  const initial = run(process.execPath, [join(root, "node_modules/vitest/vitest.mjs"), "run", file],
    { ORACLE_SEED: "7", npm_config_user_agent: "npm/11" });
  assert.equal(initial.status, 1, initial.output);
  const replay = /^Replay: (.+)$/m.exec(initial.output)?.[1];
  const rerun = /^Rerun: (.+)$/m.exec(initial.output)?.[1];
  assert.ok(replay && rerun, initial.output);
  assert.match(replay, /npx --no -- oracle-replay/);
  assert.match(rerun, /fixed seed 1: generated/);
  const failure = run("/bin/sh", ["-c", replay]);
  assert.equal(failure.status, 1, failure.output);
  assert.match(failure.output, /Counterexample: 41\b/);
  assert.match(failure.output, /oracle-replay: property failed: price\.total/);
  law(false);
  for (const command of [replay, rerun]) {
    const repaired = run("/bin/sh", ["-c", command]);
    assert.equal(repaired.status, 0, repaired.output);
    assert.match(repaired.output, /oracle-replay: passed:/);
  }
  law(false, "price.other");
  const absent = run("/bin/sh", ["-c", replay]);
  assert.notEqual(absent.status, 0);
  assert.match(absent.output, /oracle-replay: never ran:/);

  writeFileSync(join(cwd, file), String.raw`
    import { appendFileSync } from "node:fs";
    import fc from "fast-check";
    import { expect } from "vitest";
    import { oracleProperty, pass } from "tenkei/oracles/vitest";
    for (const id of ["stock.count", "stock.other"]) oracleProperty({
      id,
      law: { statement: "Counts are nonnegative", authority: "catalog", limits: "0 through 100" },
      histories: {
        arbitrary: fc.integer({ min: 0, max: 100 }), runs: 2, fixedSeeds: [7],
        constructed: [{ name: "empty", enters: ["zero"], build: () => 0 }],
        states: ["zero"]
      },
      model: n => n,
      driver(n) { appendFileSync("calls", JSON.stringify([expect.getState().currentTestName, n]) + "\n"); },
      reached: n => n === 0 ? ["zero"] : [],
      check: () => pass
    });
  `);
  const args = [join(root, "node_modules/vitest/vitest.mjs"), "run", file];
  const target = { ORACLE_SEED: "42", ORACLE_PATH: "0", ORACLE_PROPERTY: "stock.count" };
  for (const [extra, message] of [
    [target, /ORACLE_PATH of a generated source requires ORACLE_UNIT/],
    [{ ...target, ORACLE_UNIT: "random seed: absent" }, /ORACLE_UNIT names "random seed: absent"/],
    [{ ORACLE_UNIT: "random seed: empty" }, /ORACLE_UNIT requires ORACLE_PROPERTY/],
  ]) {
    const rejected = run(process.execPath, args, extra);
    assert.equal(rejected.status, 1, rejected.output);
    assert.match(rejected.output, message);
  }
  const selected = run(process.execPath, args, { ...target, ORACLE_UNIT: "random seed: empty" });
  assert.equal(selected.status, 0, selected.output);
  assert.deepEqual(JSON.parse(readFileSync(join(cwd, "calls"), "utf8")), ["stock.count > random seed: empty", 0]);

  writeFileSync(join(cwd, file), `
    import { oracleProperty, pass } from "tenkei/oracles/vitest";
    oracleProperty({
      id: "stock.count",
      law: { statement: "The count is nonnegative", authority: "catalog", limits: "one item" },
      histories: [1, 2], model: n => n, driver() {},
      reached: () => ["stock"], check: () => pass
    });
  `);
  for (const extra of [{}, target]) {
    const enumerated = run(process.execPath, args, extra);
    assert.equal(enumerated.status, 0, enumerated.output);
  }

  writeFileSync(join(cwd, file), String.raw`
    import { appendFileSync } from "node:fs";
    import fc from "fast-check";
    import { oracleProperty, pass } from "tenkei/oracles/vitest";
    oracleProperty({
      id: "stock.count",
      law: { statement: "An empty stock reaches zero", authority: "catalog", limits: "0 through 100" },
      histories: {
        arbitrary: fc.integer({ min: 0, max: 100 }), runs: 2, fixedSeeds: [7],
        fixed: [{ name: "low", history: 1 }, { name: "low.1", history: 2, enters: ["zero"] }],
        constructed: [{ name: "low", enters: ["zero"], build: () => 0 }],
        states: ["zero"]
      },
      model: n => n,
      driver(n) { appendFileSync("fixed-calls", String(n)); },
      reached: n => n === 0 ? ["zero"] : [],
      check: () => pass
    });
  `);
  const fixed = run(process.execPath, [...args, "-t", "fixed history: low$"]);
  assert.equal(fixed.status, 0, fixed.output);
  assert.equal(readFileSync(join(cwd, "fixed-calls"), "utf8"), "111");
  const missed = run(process.execPath, [...args, "-t", "^stock.count fixed history: low.1$"], { npm_config_user_agent: "npm/11" });
  assert.equal(missed.status, 1, missed.output);
  assert.match(missed.output, /fixed history "low.1" did not enter zero/);
  const retry = /^Rerun: (.+)$/m.exec(missed.output)?.[1];
  assert.ok(retry, missed.output);
  const rerunFixed = run("/bin/sh", ["-c", retry]);
  assert.equal(rerunFixed.status, 1, rerunFixed.output);
  assert.match(rerunFixed.output, /fixed history "low.1" did not enter zero/);
  assert.equal(readFileSync(join(cwd, "fixed-calls"), "utf8"), "11122");

  writeFileSync(join(cwd, file), `
    import fc from "fast-check";
    import { beforeAll, afterAll, vi } from "vitest";
    import { writeFileSync } from "node:fs";
    import { oracleProperty, pass } from "tenkei/oracles/vitest";
    beforeAll(() => {
      vi.spyOn(Math, "random").mockReturnValue(0.25);
      vi.spyOn(console, "info").mockImplementation(() => {});
    });
    afterAll(() => {
      writeFileSync("logs.json", JSON.stringify(console.info.mock.calls.flat()));
      vi.restoreAllMocks();
    });
    oracleProperty({
      id: "stock.count",
      law: { statement: "Counts are nonnegative", authority: "catalog", limits: "0 through 100" },
      histories: {
        arbitrary: fc.integer({ min: 0, max: 100 }), runs: 2, fixedSeeds: [7],
        constructed: [{ name: "empty", enters: [], build: () => 0 }]
      },
      model: n => n, driver() {}, check: () => pass
    });
  `);
  for (const [extra, expected] of [[{}, -1073741824], [{ ORACLE_SEED: "42" }, 42]]) {
    const campaign = run(process.execPath, args, extra);
    assert.equal(campaign.status, 0, campaign.output);
    const logs = JSON.parse(readFileSync(join(cwd, "logs.json"), "utf8"));
    const seeds = logs.filter(line => line.startsWith("ORACLE_SEED ")).map(line => JSON.parse(line.slice(12)));
    assert.deepEqual(seeds, [{ property: "stock.count", seed: expected }], campaign.output);
  }

  writeFileSync(join(cwd, file), `
    import { appendFileSync } from "node:fs";
    import { oracleProperty, differs, pass } from "tenkei/oracles/vitest";
    oracleProperty({
      id: "stock.count",
      law: { statement: "Reported stock matches inventory", authority: "catalog", limits: "zero or one" },
      histories: { enumerated: [0, 1], states: ["empty", "available"] },
      label: n => "count " + n,
      model: n => n,
      driver(n, observe) {
        appendFileSync("inventory", n + " ");
        if (n === 1 && process.env.THROW_AVAILABLE) throw new Error("driver stopped");
        observe("count", n);
      },
      reached: n => n === 0 ? ["empty"] : process.env.OMIT_AVAILABLE ? [] : ["available"],
      check: (_, trace, expected) => differs("count", "stock.count", trace[0].value, expected) ?? pass,
      calibrations: [{
        name: "lost item", law: "stock.count", history: { enumerated: 1 },
        driver(n, observe) {
          appendFileSync("inventory", "mutant-" + n + " ");
          observe("count", n - 1);
        }
      }]
    });
  `);
  for (const [filter, calls, omit, stop] of [
    ["calibration: lost item$", "1 mutant-1", false],
    ["reach$", "0 1", false],
    ["", "0 0 0 1 1 1 1 mutant-1", false],
    ["reach$", "0 1", true],
    ["reach$", "0 1", false, true],
  ]) {
    const log = join(cwd, "inventory");
    writeFileSync(log, "");
    const result = run(process.execPath, filter ? [...args, "-t", filter] : args, {
      OMIT_AVAILABLE: omit ? "1" : "", THROW_AVAILABLE: stop ? "1" : "",
    });
    assert.equal(result.status, omit || stop ? 1 : 0, result.output);
    if (omit || stop) assert.match(result.output, /no enumerated history entered available/);
    const observed = readFileSync(log, "utf8").trim().split(" ");
    assert.deepEqual(filter ? observed : observed.sort(), calls.split(" "), result.output);
  }

  writeFileSync(join(cwd, file), `
    import { appendFileSync } from "node:fs";
    import fc from "fast-check";
    import { oracleProperty, differs, pass } from "tenkei/oracles/vitest";
    const fixed = ["first", "second"].map(name => ({ name, history: { count: 1 } }));
    const origins = new WeakMap(fixed.map(({ name, history }) => [history, name]));
    let resolutions = 0;
    class Plan {
      #origin;
      constructor(history) { this.#origin = origins.get(history) + "-" + ++resolutions; }
      origin() { return this.#origin; }
    }
    for (const id of ["stock.direct", "stock.resolved"]) {
      const origin = plan => id === "stock.direct" ? origins.get(plan) : plan.origin();
      const driver = count => (plan, observe) => {
        appendFileSync(id, origin(plan) + " ");
        observe("count", count);
      };
      oracleProperty({
        id,
        law: { statement: "One item is in stock", authority: "catalog", limits: "one item" },
        histories: { arbitrary: fc.record({ count: fc.constant(1) }), fixed, runs: 1 },
        resolve: id === "stock.resolved" ? history => new Plan(history) : undefined,
        model: () => 1,
        driver: driver(1),
        check: (_, trace, expected) => differs("count", id, trace[0].value, expected) ?? pass,
        calibrations: [
          { name: "missing stock", history: { fixed: "second" }, law: id, driver: driver(0) },
          {
            name: "incorrect trace", history: { fixed: "second" }, law: id,
            corrupt(trace, plan) {
              appendFileSync("corruption", origin(plan));
              return [{ ...trace[0], value: 0 }];
            }
          }
        ]
      });
    }
  `);
  const origins = run(process.execPath, [...args, "-t", "calibration: missing stock$"]);
  assert.equal(origins.status, 0, origins.output);
  assert.equal(readFileSync(join(cwd, "stock.direct"), "utf8"), "second second ");
  assert.equal(readFileSync(join(cwd, "stock.resolved"), "utf8"), "second-1 second-2 ");
  const corrupted = run(process.execPath, [...args, "-t", "stock.resolved.*calibration: incorrect trace$"]);
  assert.equal(corrupted.status, 0, corrupted.output);
  assert.equal(readFileSync(join(cwd, "corruption"), "utf8"), "second-1");
  assert.equal(readFileSync(join(cwd, "stock.resolved"), "utf8"), "second-1 second-2 second-1 ");

  writeFileSync(join(cwd, file), `
    import { appendFileSync } from "node:fs";
    import fc from "fast-check";
    import { oracleProperty, differs, pass } from "tenkei/oracles/vitest";
    oracleProperty({
      id: "stock.count",
      law: { statement: "Stock matches the input", authority: "catalog", limits: "0 through 100" },
      histories: {
        arbitrary: fc.integer({ min: 0, max: 100 }), runs: 1, fixedSeeds: [7],
        bases: 1, drawnBases: 1,
        constructed: [
          { name: "copy", enters: [], build: n => n },
          { name: "only fixed", enters: [], build: n => n, drawnBases: 0 }
        ]
      },
      model: n => n,
      driver(n, observe) {
        appendFileSync("draws", n + " ");
        observe("count", n === 24 ? 0 : n);
      },
      check: (_, trace, expected) => differs("count", "stock.count", trace[0].value, expected) ?? pass
    });
  `);
  const draws = join(cwd, "draws");
  const drawn = run(process.execPath, [...args, "-t", "fixed seed 7: copy$"],
    { ORACLE_SEED: "42", npm_config_user_agent: "npm/11" });
  assert.equal(drawn.status, 1, drawn.output);
  assert.match(readFileSync(draws, "utf8"), /^0 24 /);
  const replayDraw = /^Replay: (.+)$/m.exec(drawn.output)?.[1];
  assert.ok(replayDraw, drawn.output);
  writeFileSync(draws, "");
  const repeated = run("/bin/sh", ["-c", replayDraw]);
  assert.equal(repeated.status, 1, repeated.output);
  assert.match(repeated.output, /oracle-replay: property failed: stock\.count/);
  assert.equal(readFileSync(draws, "utf8"), "24 ");
  writeFileSync(draws, "");
  const noDraws = run(process.execPath, [...args, "-t", "fixed seed 7: only fixed$"], { ORACLE_SEED: "42" });
  assert.equal(noDraws.status, 0, noDraws.output);
  assert.equal(readFileSync(draws, "utf8").trim().split(" ").length, 1);

  writeFileSync(join(cwd, file), `
    import fc from "fast-check";
    import { oracleProperty, pass } from "tenkei/oracles/vitest";
    oracleProperty({
      id: "stock.invalid",
      law: { statement: "Observe a count", authority: "catalog", limits: "zero" },
      histories: { arbitrary: fc.constant(0), fixedSeeds: [7], runs: 1 },
      model: () => 0,
      driver(_, observe) { observe("odd", { reason: Symbol() }); },
      check: () => pass
    });
  `);
  const invalid = run(process.execPath, [...args, "-t", "fixed seed 7: generated$"],
    { ORACLE_SEED: "42", npm_config_user_agent: "npm/11" });
  assert.equal(invalid.status, 1, invalid.output);
  const diagnostic = /observation 0 \("odd"\) \.reason: a symbol is not observation data/;
  assert.match(invalid.output, diagnostic);
  const replayInvalid = /^Replay: (.+)$/m.exec(invalid.output)?.[1];
  assert.ok(replayInvalid, invalid.output);
  const repeatedInvalid = run("/bin/sh", ["-c", replayInvalid]);
  assert.equal(repeatedInvalid.status, 1, repeatedInvalid.output);
  assert.match(repeatedInvalid.output, diagnostic);
  assert.match(repeatedInvalid.output, /oracle-replay: property failed: stock\.invalid/);

  // Upstream's child-schemata JS fixture supplies no limits at runtime.
  for (const missing of [true, false]) {
    writeFileSync(join(cwd, file), `
      import { oracleProperty, pass } from "tenkei/oracles/vitest";
      oracleProperty({
        id: "child-only",
        law: { statement: "A child runs", authority: "fixture" ${missing ? "" : ', limits: ""'} },
        histories: [false, true],
        model: () => 0,
        driver(_, observe) { observe("count", 0); },
        check: () => pass
      });
    `);
    const limits = run(process.execPath, args, { ORACLE_SEED: "42" });
    assert.equal(limits.status, missing ? 0 : 1, limits.output);
    if (!missing) assert.match(limits.output, /requires a statement, authority and limits/);
  }
});
