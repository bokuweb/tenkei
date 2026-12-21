import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

test("packed oracle-gaps runs a typed source and validates legacy arguments", { skip: process.platform === "win32" }, t => {
  const root = resolve(import.meta.dirname, "../..");
  mkdirSync(join(root, "target"), { recursive: true });
  const cwd = mkdtempSync(join(root, "target/gaps-bin-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env, npm_config_offline: "true" };
  const archive = execFileSync("npm", ["pack", "--ignore-scripts", "--silent", "--pack-destination", cwd],
    { cwd: root, encoding: "utf8", env }).trim();
  writeFileSync(join(cwd, "package.json"), '{"private":true,"type":"module"}');
  execFileSync("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", join(cwd, archive)], { cwd, env });
  writeFileSync(join(cwd, "price.ts"), "export function cost(n: number) { return n * 2; }");
  writeFileSync(join(cwd, "price.test.mjs"), `
    import test from "node:test";
    import assert from "node:assert/strict";
    import { cost } from "./price.ts";
    test("two items", () => assert.equal(cost(2), 4));
  `);
  writeFileSync(join(cwd, "prices.json"), '{"files":["price.ts"],"compilerOptions":{"types":[],"strict":true}}');
  function run(args, status) {
    const child = spawnSync(join(cwd, "node_modules/.bin/oracle-gaps"), args, { cwd, env, encoding: "utf8", timeout: 60000 });
    assert.ifError(child.error);
    assert.equal(child.status, status, child.stdout + child.stderr);
    return child.stdout + child.stderr;
  }
  assert.match(run(["--help"], 0), /--tsconfig/);
  for (const flag of ["--mutant-limit", "--first-limit"]) {
    assert.match(run([flag, "0"], 2), new RegExp("Invalid " + flag));
  }
  assert.match(run(["--project", "x", "--tsconfig", "y"], 2), /either --project or --tsconfig/);
  const output = run(["--package", ".", "--source", "price.ts", "--ordinary", "--tsconfig", "prices.json",
    "--first-limit", "1", "--mutant-limit", "1", "--seed", "42", "--no-store"], 0);
  assert.match(output, /--first-limit is retired/);
  assert.match(output, /--mutant-limit is retired/);
  const report = JSON.parse(readFileSync(join(cwd, "gaps/results.json"), "utf8"));
  assert.equal(report.options.project, "prices.json");
  assert.equal(report.baseline[0].passed, 1);
  assert.ok(report.results.some(row => row.outcome === "killed"));
  writeFileSync(join(cwd, "vitest.price.config.mjs"), 'export default {test:{include:["order.oracle.test.ts","price.test.mjs"]}}');
  writeFileSync(join(cwd, "order.oracle.test.ts"), `
    import { oracleProperty, differs, pass } from "tenkei/oracles/vitest";
    import { cost } from "./price.ts";
    oracleProperty({
      id: "order.total", owns: ["price.ts"],
      law: { statement: "Charge twice the quantity", authority: "catalog", limits: "one line" },
      histories: [2, 3], model: n => n * 2,
      async driver(n, observe) { observe("total", await cost(n)); },
      check(_, trace, expected) { return differs("total", "order.total", trace[0].value, expected) ?? pass; },
    });
  `);
  assert.match(run(["--pool", "bad"], 2), /Invalid --pool/);
  const prior = { provisional: false, options: { pkg: root }, results: [
    { key: "price.ts#authored:wrong", outcome: "survived", probeGuard: true },
    { key: "price.ts#authored:same", outcome: "unowned" },
  ] };
  writeFileSync(join(cwd, "prior.json"), JSON.stringify(prior));
  assert.match(run(["--gaps-of", "prior.json"], 2), /different package/);
  prior.options.pkg = cwd;
  writeFileSync(join(cwd, "prior.json"), JSON.stringify(prior));
  assert.match(run(["--gaps-of", "prior.json"], 2), /contains no gaps/);
  for (const pool of ["threads", "forks"]) {
    run(["--config", "vitest.price.config.mjs", "--source", "price.ts", "--pool", pool,
      "--sample", "1", "--out", pool, "--no-store", "--seed", "42"], 0);
    const result = JSON.parse(readFileSync(join(cwd, pool, "results.json"), "utf8"));
    assert.equal(result.baseline[0].file, "order.oracle.test.ts");
    assert.equal(result.results.length, 1);
    assert.equal(result.results[0].outcome, "killed");
    assert.deepEqual(result.results[0].laws, ["order.total"]);
    assert.equal(readFileSync(join(cwd, "price.ts"), "utf8"), "export function cost(n: number) { return n * 2; }");
  }
  // One failing case followed by a timeout must never count as a confirmed kill.
  writeFileSync(join(cwd, "slow.json"), JSON.stringify({
    id: "slow", author: "orders", intent: "wrong total and stalled calculation", source: "price.ts",
    find: "n * 2", replace: "n === 2 ? 0 : new Promise(resolve => setTimeout(() => resolve(0), 800))",
  }));
  run(["--pool", "threads", "--test", "order.oracle.test.ts", "--test-timeout", "200",
    "--source", "price.ts", "--mutants", "slow.json", "--only", "authored:slow", "--out", "slow"], 0);
  const mixed = JSON.parse(readFileSync(join(cwd, "slow/results.json"), "utf8"));
  assert.deepEqual(mixed.results.map(row => row.outcome), ["timeout"]);
  writeFileSync(join(cwd, "projects.mjs"), `export default { test: { projects:
    ["west", "east"].map(name => ({ test: { name, include: ["mixed.test.ts"], env: { REGION: name } } }))
  } }`);
  writeFileSync(join(cwd, "mixed.test.ts"), `
    import { test, expect } from "vitest";
    import { oracleProperty, pass, differs } from "tenkei/oracles/vitest";
    import { cost } from "./price.ts";
    test("retail", () => expect(cost(process.env.REGION === "east" ? 1 : 0)).toBe(process.env.REGION === "east" ? 2 : 0));
    oracleProperty({
      id: "free", owns: ["price.ts"], work: { ratio: 1 },
      law: { statement: "Free empty order", authority: "catalog", limits: "empty" },
      histories: [0], model: () => 0,
      driver(n, observe) { observe("total", cost(n)); },
      check(_, trace, expected) { return differs("total", "free", trace[0].value, expected) ?? pass; },
    });
  `);
  for (const [id, replace] of [["wrong", "n * 3"], ["work", "(n + 0) * 2"], ["both", "(n + 0) * 3"]]) {
    writeFileSync(join(cwd, id + ".json"), JSON.stringify({
      id, author: "orders", intent: "price calculation", source: "price.ts", find: "n * 2", replace,
    }));
    run(["--config", "projects.mjs", "--ordinary", "--pool", id === "wrong" ? "threads" : "forks",
      "--mutants", id + ".json", "--only", "authored:" + id, "--out", id, "--seed", "42", "--no-store"], 0);
    const { baseline, results } = JSON.parse(readFileSync(join(cwd, id, "results.json"), "utf8"));
    assert.deepEqual(baseline.map(b => [b.project, b.registrations.length]), [["east", 2], ["west", 2]]);
    const row = results[0];
    if (id === "wrong") {
      assert.equal(row.outcome, "survived");
      assert.deepEqual(row.laws, []);
      assert.deepEqual(row.ordinary_evidence.map(e => [e.project, e.law, e.seed]), [["east", "retail", 42]]);
    } else {
      assert.equal(row.outcome, "killed", JSON.stringify(results));
      if (id === "both") assert.deepEqual(row.ordinary_evidence.map(e => e.project), ["east"]);
      assert.deepEqual(row.laws, ["work bound"]);
      assert.deepEqual(row.evidence.map(e => e.project), ["east", "west"]);
    }
  }
});
