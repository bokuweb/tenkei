import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
});
