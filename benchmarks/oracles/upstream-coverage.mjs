import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const revision = "8b8a3d1ee4dcfffcc331069c9d2026e39d054902";
const digest = "35cbd595b9ae8dd212dd4761d48efe97aa05dc032d153d88cf5357c1fea8edf6";
const out = resolve(process.argv[2] ?? join(import.meta.dirname, "upstream-results.json"));
const archive = process.argv[3] ? readFileSync(process.argv[3]) : execFileSync("curl",
  ["-fsSL", "--retry", "3", "https://codeload.github.com/TanStack/oracles/tar.gz/" + revision],
  { maxBuffer: 8 * 1024 * 1024 });
assert.equal(createHash("sha256").update(archive).digest("hex"), digest);
const deps = join(import.meta.dirname, "node_modules");
const repo = resolve(import.meta.dirname, "../..");
const vitest = join(deps, "vitest/vitest.mjs");
const read = path => readFileSync(path, "utf8");
const json = path => JSON.parse(read(path));
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^(ORACLE_|TENKEI_|ACME_ORACLE_|OTHER_ORACLE_)/.test(key)));
const base = join(repo, "target/oracles");
mkdirSync(base, { recursive: true });
const tmp = mkdtempSync(join(base, "upstream-"));
const pkg = join(tmp, "packages/oracles");
const framework = ["config.test.ts", "config-oracle.property.test.ts", "route-oracle.property.test.ts",
  "within-turns-oracle.property.test.ts", "oracle-property-scheduler-oracle.property.test.ts"];

function inventory() {
  execFileSync("tar", ["-xzf", "-", "--strip-components=1", "-C", tmp], { input: archive });
  const files = readdirSync(tmp, { recursive: true }).filter(name => /\.test(?:-d)?\.[cm]?[jt]s$/.test(name)).sort();
  const outside = files.filter(name => !name.startsWith("packages/oracles/"));
  const inside = files.filter(name => name.startsWith("packages/oracles/")).map(name => relative(pkg, join(tmp, name)));
  const types = inside.filter(name => name.endsWith(".test-d.ts"));
  const runtime = inside.filter(name => !types.includes(name));
  symlinkSync(deps, join(pkg, "node_modules"), "dir");
  const compiler = join(tmp, "packages/node_modules/typescript-for-tanstack-oracles");
  mkdirSync(compiler, { recursive: true });
  symlinkSync(join(repo, "node_modules/typescript/lib"), join(compiler, "lib"), "dir");
  writeFileSync(join(compiler, "package.json"), JSON.stringify({ main: "./lib/typescript.js" }));
  writeFileSync(join(pkg, "inventory.mjs"), 'export default {test:{include:["tests/**/*.test.ts","oracle-gaps/**/*.test.mjs"],maxWorkers:3,server:{deps:{inline:[/@tanstack\\/oracles/]}}}}');
  execFileSync(process.execPath, [vitest, "list", "--config", "inventory.mjs", "--json=listing.json"],
    { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, timeout: 240000 });
  const listing = json(join(pkg, "listing.json"));
  const counts = Object.create(null);
  for (const { file } of listing) {
    const name = relative(pkg, file);
    counts[name] = (counts[name] ?? 0) + 1;
  }
  assert.deepEqual(Object.keys(counts).sort(), runtime);
  return { revision, digest, version: json(join(pkg, "package.json")).version, node: process.version,
    vitestVersion: json(join(deps, "vitest/package.json")).version, typescript: json(join(repo, "node_modules/typescript/package.json")).version,
    seed: 42, files: files.length, outside, types, runtime: runtime.length, collected: listing.length,
    counts: Object.fromEntries(runtime.map(f => [f, counts[f]])) };
}

function compare(engine, counts) {
  const local = engine !== "tanstack";
  const adapted = engine === "vitest";
  const dist = local ? join(repo, "npm/dist/npm") : join(deps, "@tanstack/oracles/dist/esm");
  const entry = adapted ? join(import.meta.dirname, "vitest-adapter.mjs") : join(dist, local ? "oracles.js" : "index.js");
  const subject = name => local ? entry : join(dist, name + ".js");
  const results = {};
  for (const file of adapted ? framework.slice(1) : [...framework, "package.test.ts"]) {
    const name = "tests/" + file;
    const source = read(join(pkg, name))
      .replaceAll(/\.\.\/src\/index(?:\.js)?\b/g, entry)
      .replaceAll("../src/oracle-property", subject("oracle-property"))
      .replaceAll(/\.\.\/src\/oracle-replay-witness(?:\.js)?/g, subject("oracle-replay-witness"))
      .replaceAll("../src/oracle-config.js", subject("oracle-config"))
      .replaceAll("../src/route", join(dist, "route.js"))
      .replaceAll("../package.json", join(local ? repo : join(deps, "@tanstack/oracles"), "package.json"));
    const test = "tests/" + engine + "-" + file;
    writeFileSync(join(pkg, test), source);
    const report = engine + "-" + file + ".json";
    const pattern = file === "package.test.ts" ? ["-t", "exports the framework|offers the main entry|exports the route helpers"] : [];
    const run = spawnSync(process.execPath, [vitest, "run", test, "--config", "inventory.mjs",
      "--reporter=json", "--outputFile=" + report, ...pattern],
      { cwd: pkg, env: file === "config.test.ts" ? env : { ...env, ORACLE_SEED: "42" }, encoding: "utf8", timeout: 60000 });
    assert.ok([0, 1].includes(run.status), run.error?.message ?? run.stderr);
    const suites = json(join(pkg, report)).testResults;
    assert.equal(suites.length, 1);
    const [suite] = suites;
    const planned = adapted ? 1 : pattern.length ? 3 : counts[name];
    const active = suite.assertionResults.filter(t => t.status !== "skipped" && t.status !== "pending");
    const passed = active.filter(t => t.status === "passed").length;
    const failed = active.filter(t => t.status === "failed").map(t => t.fullName);
    const missing = planned - passed - failed.length;
    assert.ok(missing >= 0);
    assert.equal(run.status, Number(passed !== planned));
    if (!local) assert.equal(passed, planned, suite.message || run.stderr);
    results[name] = { planned, passed, failed, missing,
      error: suite.message?.split("\n")[0].replaceAll(tmp, "<upstream>").replaceAll(repo, "<repo>") || undefined };
  }
  if (adapted) return { results };
  const typeFile = "tests/" + engine + "-inference.ts";
  writeFileSync(join(pkg, typeFile), read(join(pkg, "tests/property-inference.test-d.ts")).replaceAll("../src/index.js", entry));
  const compile = spawnSync(process.execPath, [join(repo, "node_modules/typescript/bin/tsc"), "--strict", "--noEmit",
    "--module", "NodeNext", "--target", "ES2022", "--skipLibCheck", "--types", "node", join(pkg, typeFile)],
    { cwd: repo, encoding: "utf8", env, timeout: 30000 });
  const diagnostics = [...compile.stdout.matchAll(/inference\.ts\((\d+),(\d+)\): error (TS\d+)/g)]
    .map(([, line, column, code]) => ({ line: Number(line), column: Number(column), code }));
  assert.equal(diagnostics.length, (compile.stdout.match(/error TS/g) ?? []).length, compile.stdout);
  assert.equal(compile.status, diagnostics.length ? 2 : 0, compile.stderr);
  if (!local) assert.equal(diagnostics.length, 0);
  return { results, diagnostics };
}

try {
  const result = inventory();
  for (const engine of ["tanstack", "tenkei", "vitest"]) result[engine] = compare(engine, result.counts);
  mkdirSync(resolve(out, ".."), { recursive: true });
  writeFileSync(out, JSON.stringify(result, null, 2) + "\n");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
