import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const revision = "8b8a3d1ee4dcfffcc331069c9d2026e39d054902";
const digest = "35cbd595b9ae8dd212dd4761d48efe97aa05dc032d153d88cf5357c1fea8edf6";
const out = resolve(process.argv[2] ?? join(import.meta.dirname, "upstream-results.json"));
const archive = process.argv[3] && process.argv[3] !== "-" ? readFileSync(process.argv[3]) : execFileSync("curl",
  ["-fsSL", "--retry", "3", "https://codeload.github.com/TanStack/oracles/tar.gz/" + revision],
  { maxBuffer: 8 * 1024 * 1024 });
assert.equal(createHash("sha256").update(archive).digest("hex"), digest);
const deps = join(import.meta.dirname, process.argv[4] === "--tail" ? "upstream-deps" : ".", "node_modules");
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

function prepare() {
  execFileSync("tar", ["-xzf", "-", "--strip-components=1", "-C", tmp], { input: archive });
  const files = readdirSync(tmp, { recursive: true }).filter(name => /\.test(?:-d)?\.[cm]?[jt]s$/.test(name)).sort();
  symlinkSync(deps, join(pkg, "node_modules"), "dir");
  // The capture suite links the workspace root's dependencies into its nested Vitest projects.
  symlinkSync(deps, join(tmp, "node_modules"), "dir");
  const compiler = join(tmp, "packages/node_modules/typescript-for-tanstack-oracles");
  mkdirSync(resolve(compiler, ".."), { recursive: true });
  symlinkSync(join(repo, "node_modules/typescript"), compiler, "dir");
  writeFileSync(join(pkg, "inventory.mjs"), 'export default {test:{include:["tests/**/*.test.ts","oracle-gaps/**/*.test.mjs"],maxWorkers:3,server:{deps:{inline:[/@tanstack\\/oracles/]}}}}');
  return files;
}

function inventory() {
  const files = prepare();
  const outside = files.filter(name => !name.startsWith("packages/oracles/"));
  const inside = files.filter(name => name.startsWith("packages/oracles/")).map(name => relative(pkg, join(tmp, name)));
  const types = inside.filter(name => name.endsWith(".test-d.ts"));
  const runtime = inside.filter(name => !types.includes(name));
  execFileSync(process.execPath, [vitest, "list", "--config", "inventory.mjs", "--json=listing.json"],
    { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, timeout: 900000 });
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
  const entry = adapted ? join(dist, "vitest.js") : join(dist, local ? "oracles.js" : "index.js");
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
    const planned = pattern.length ? 3 : counts[name];
    const active = suite.assertionResults.filter(t => t.status !== "skipped" && t.status !== "pending");
    if (adapted) {
      const original = json(join(pkg, "tanstack-" + file + ".json")).testResults[0];
      assert.deepEqual(active.map(t => t.fullName).sort(), original.assertionResults.map(t => t.fullName).sort(), name);
    }
    const passed = active.filter(t => t.status === "passed").length;
    const failed = active.filter(t => t.status === "failed").map(t => t.fullName);
    const missing = planned - passed - failed.length;
    assert.ok(missing >= 0);
    assert.equal(run.status, Number(passed !== planned));
    if (!local || adapted) assert.equal(passed, planned, suite.message || run.stderr);
    results[name] = { planned, passed, failed, missing,
      error: suite.message?.split("\n")[0].replaceAll(tmp, "<upstream>").replaceAll(repo, "<repo>") || undefined };
  }
  const typeFile = "tests/" + engine + "-inference.ts";
  writeFileSync(join(pkg, typeFile), read(join(pkg, "tests/property-inference.test-d.ts")).replaceAll("../src/index.js", entry));
  const compile = spawnSync(process.execPath, [join(repo, "node_modules/typescript/bin/tsc"), "--strict", "--noEmit",
    "--module", "NodeNext", "--target", "ES2022", "--skipLibCheck", "--types", "node", join(pkg, typeFile)],
    { cwd: repo, encoding: "utf8", env, timeout: 30000 });
  const diagnostics = [...compile.stdout.matchAll(/inference\.ts\((\d+),(\d+)\): error (TS\d+)/g)]
    .map(([, line, column, code]) => ({ line: Number(line), column: Number(column), code }));
  assert.equal(diagnostics.length, (compile.stdout.match(/error TS/g) ?? []).length, compile.stdout);
  assert.equal(compile.status, diagnostics.length ? 2 : 0, compile.stderr);
  if (!local || adapted) assert.equal(diagnostics.length, 0);
  return { results, diagnostics };
}

function gapCampaigns(counts) {
  const files = [
    "path-operations-oracle", "probe-form-oracle", "static-oracle-dispatch", "mutant-validity-oracle",
    "capture-oracle", "classify-oracle", "mutant-validity-scope-oracle", "path-spelling-oracle",
    "capture-records-oracle", "static-oracle",
  ].map(name => "oracle-gaps/gap-report-" + name + ".property.test.mjs");
  const options = { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, timeout: 3600000, stdio: ["ignore", "ignore", "inherit"] };
  execFileSync(process.execPath, [vitest, "run", ...files, "--config", "inventory.mjs",
    "--reporter=json", "--outputFile=gap.json"], options);
  const suites = json(join(pkg, "gap.json")).testResults;
  const listing = json(join(pkg, "listing.json"));
  assert.equal(suites.length, files.length);
  return Object.fromEntries(files.map(file => {
    const tests = suites.find(t => t.name === join(pkg, file)).assertionResults;
    assert.equal(tests.length, counts[file]);
    assert.ok(tests.every(t => t.status === "passed"));
    // A title can itself contain a JavaScript comparison such as a > b.
    const baseline = listing.filter(t => t.file === join(pkg, file));
    assert.deepEqual(tests.map(t => t.fullName).sort(), baseline.map(t => t.name.replace(" > ", " ")).sort(), file);
    return [file, tests.length];
  }));
}

function registrations(counts) {
  const files = [...framework.slice(1).map(f => "tests/" + f), "tests/oracle-property-self-oracle.test.ts",
    ...Object.keys(counts).filter(f => f.startsWith("oracle-gaps/"))];
  const entry = join(repo, "npm/dist/npm/vitest.js");
  for (const file of files) {
    const path = join(pkg, file);
    const source = read(path);
    const changed = source.replaceAll(/'\.\.\/src\/(index\.js|oracle-property(?:\.ts)?)'/g, () => JSON.stringify(entry));
    assert.notEqual(changed, source, file);
    writeFileSync(path, changed);
  }
  const options = { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, timeout: 900000 };
  execFileSync(process.execPath, [vitest, "list", "--config", "inventory.mjs", "--json=registered.json", ...files], options);
  const upstream = json(join(pkg, "listing.json"));
  const local = json(join(pkg, "registered.json"));
  const units = {};
  const results = {};
  for (const file of files) {
    const path = join(pkg, file);
    const titles = local.filter(t => t.file === path).map(t => t.name);
    const ids = [...new Set(titles.map(name => name.split(" ")[0]))].sort();
    const names = upstream.filter(t => t.file === path).map(t => t.name);
    assert.equal(names.length, counts[file]);
    assert.deepEqual(ids, [...new Set(names.map(name => name.split(" > ")[0]))].sort(), file);
    results[file] = ids;
    const remaining = new Map();
    for (const name of names) remaining.set(name, (remaining.get(name) ?? 0) + 1);
    let matched = 0;
    for (const title of titles) {
      const count = remaining.get(title);
      if (!count) continue;
      remaining.set(title, count - 1);
      matched++;
    }
    assert.equal(titles.length, names.length, file);
    assert.equal(matched, names.length, file);
    units[file] = { upstream: names.length, vitest: titles.length, matched };
  }
  return { registered: results, units };
}

const cli = "tests/oracle-replay-command.test.ts";
const self = "tests/oracle-property-self-oracle.test.ts";

function useTenkeiFixture() {
  const path = join(pkg, "tests/oracle-property-self-oracle-fixture.ts");
  const child = read(path);
  assert.ok(child.includes("../src/index.js"));
  writeFileSync(path, child.replaceAll("../src/index.js", join(repo, "npm/dist/npm/vitest.js")));
  return () => writeFileSync(path, child);
}

function childSuites(producer, runner, counts) {
  const local = producer === "tenkei";
  const entry = join(repo, "npm/dist/npm/vitest.js");
  const command = join(pkg, cli);
  const source = read(command);
  let spec = source;
  if (local) {
    spec = spec.replace("join(packageDirectory, `src/index.ts`)", JSON.stringify(entry));
    assert.notEqual(spec, source);
  }
  if (runner === "tenkei") {
    const original = "join(packageDirectory, `oracle-replay/index.mjs`)";
    assert.ok(spec.includes(original));
    spec = spec.replace(original, JSON.stringify(join(repo, "npm/oracle-replay.js")));
  }
  writeFileSync(command, spec);
  if (local && producer === runner) useTenkeiFixture();
  const originCases = [
    "review equal fixed input origins",
    "review fixed private slots without resolve",
    "review fixed plain identity metadata",
    "review fixed identity and private slots",
    "review enumerated identity metadata",
    "bound constructed drivers rebuild seeded plans",
    "selected clean driver errors cannot search for another history",
    "round2 selected (fixed|constructed|enumerated) difference never searches",
    "bound (right|no-op|wrong-law|inapplicable|throws) requires the designated rejection",
    "round2 bound calibrations keep stdout quiet",
    "bound calibrations use only their selected histories",
    "a failed selected clean run cannot search for another",
    "a selected history must prove its declared reach",
    "enumerated histories can be selected by label",
  ];
  const registration = [
    ...originCases,
    "a constructed history named ", "two constructed histories ", "two fixed histories ",
    "owns given ", "owns with ", "a work bound below ", "a work bound that is not finite",
    "a null work bound", "predict on an enumerated", "an owns error",
    "a fixed history outside",
    "a constructed history outside",
    "the first fixed history the arbitrary",
    "a fixed history through",
    "a constructed history through",
    "a constructed history whose build throws",
    "a probe-bound state needs predict",
    "predict needs a probe-bound state",
    "an enumerated source with",
    "a label that names",
    "a calibration that requires the empty",
    "a calibration that requires a pattern matching",
    "an unregistered enumerated",
    "round2 generated fixed history rejects undeclared reach",
    "a replayed campaign failure reproduces its path",
    "the determinism test also samples generated histories",
    "a required state needs a constructed history",
    "a law violation outranks a constructed history",
    "a constructed history must enter",
    "a fixed history must enter",
    "each unit decides its own first failure",
    "a generated unit's replay runs only that unit",
    "a unit's rerun runs it beside",
    "a second fixed seed",
    "an ordinary run's random",
    "a replay command under a custom prefix",
    "invalid binding [0-5] fails at registration",
    "a violating enumerated history counts",
    "a rerun command escapes a label",
    "a driver error after a violation is the violation",
    "a calibration skips a candidate whose clean trace fails",
    "calibrations need the named law",
    "a mutant driver calibration",
    "a calibration that requires a difference its violation has",
    "a calibration that requires a difference its violation lacks",
    "a difference that is not text fails a calibration",
    "a calibration's wrong law decides",
    "the reach test does not run again a history whose driver threw",
    "UNIT without PROPERTY",
    "UNIT alone fails",
    "PATH requires SEED before UNIT",
    "a retired variable's message names UNIT",
    "a UNIT that names a random unit",
    "a path replay of a generated",
    "a UNIT that names no",
    "a UNIT on an enumerated",
  ];
  const results = {};
  for (const file of producer === runner ? [self, cli] : [cli]) {
    const pattern = file === self ? ["-t", "fixed history: (" + registration.join("|") + ")"] : [];
    const report = join(pkg, "child-" + producer + "-" + runner + "-" + file.slice(6) + ".json");
    const run = spawnSync(process.execPath, [vitest, "run", file, "--config", "inventory.mjs",
      "--reporter=json", "--outputFile=" + report, ...pattern],
      { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, encoding: "utf8", timeout: 2100000 });
    assert.ok([0, 1].includes(run.status), run.error?.message ?? run.stderr);
    const suites = json(report).testResults;
    assert.equal(suites.length, 1);
    const tests = suites[0].assertionResults;
    assert.equal(tests.length, counts[file]);
    const active = tests.filter(t => t.status === "passed" || t.status === "failed");
    assert.equal(active.length, file === self ? 174 : counts[file], suites[0].message);
    const failed = active.filter(t => t.status === "failed").map(t => t.fullName);
    assert.equal(run.status, Number(failed.length > 0));
    assert.deepEqual(failed, [], suites[0].message || active.find(t => t.status === "failed")?.failureMessages[0]);
    if (file === cli) writeFileSync(command, source);
    results[file] = { passed: active.length - failed.length, failed, selected: active.map(t => t.fullName) };
  }
  return results;
}

function fullComparison() {
  const result = inventory();
  for (const engine of ["tanstack", "tenkei", "vitest"]) result[engine] = compare(engine, result.counts);
  // Keep generated replay fixtures and pnpm workspace discovery inside the disposable checkout.
  mkdirSync(join(tmp, ".git"));
  rmSync(join(tmp, "pnpm-workspace.yaml"));
  const tanstack = childSuites("tanstack", "tanstack", result.counts);
  const tenkei = childSuites("tenkei", "tenkei", result.counts);
  const tanstackToTenkei = childSuites("tanstack", "tenkei", result.counts);
  const tenkeiToTanstack = childSuites("tenkei", "tanstack", result.counts);
  for (const pair of [tenkei, tanstackToTenkei, tenkeiToTanstack]) {
    for (const file of Object.keys(pair)) assert.deepEqual(pair[file].selected, tanstack[file].selected);
  }
  result.children = { tanstack, tenkei, tanstackToTenkei, tenkeiToTanstack };
  const original = gapCampaigns(result.counts);
  Object.assign(result, registrations(result.counts));
  const adapted = Object.fromEntries(Object.entries(result.units).map(([file, stats]) => [file, stats.vitest]));
  result.gaps = { upstream: original, vitest: gapCampaigns(adapted) };
  mkdirSync(resolve(out, ".."), { recursive: true });
  writeFileSync(out, JSON.stringify(result, null, 2) + "\n");
}

try {
  if (process.argv[4] === "--tail") {
    assert.notEqual(out, join(import.meta.dirname, "upstream-results.json"));
    const prior = json(join(import.meta.dirname, "upstream-results.json"));
    const current = inventory();
    assert.equal(current.revision, prior.revision);
    assert.deepEqual(current.counts, prior.counts);
    const { compareTail } = await import("./upstream-tail.mjs");
    compareTail({ prior, pkg, vitest, env, repo, out, json, self, cli, deps });
  } else if (process.argv[4] === "--keys") {
    assert.notEqual(out, join(import.meta.dirname, "upstream-results.json"));
    prepare();
    const { loadTenkei } = await import("../../npm/dist/npm/node.js");
    const { compareKeys } = await import("./generated-keys.mjs");
    const report = { revision, oracles: json(join(deps, "@tanstack/oracles/package.json")).version,
      typescript: (await import("typescript")).default.version, ...compareKeys(pkg, await loadTenkei()) };
    mkdirSync(resolve(out, ".."), { recursive: true });
    writeFileSync(out, JSON.stringify(report, null, 2) + "\n");
  } else if (process.argv[4] === "--surface") {
    assert.notEqual(out, join(import.meta.dirname, "upstream-results.json"));
    prepare();
    const { compareTypes } = await import("./upstream-types.mjs");
    const { surface } = await import("./upstream-surface.mjs");
    const report = { revision, ...surface({ repo, deps, pkg, vitest, env }), inference: compareTypes(pkg, deps) };
    mkdirSync(resolve(out, ".."), { recursive: true });
    writeFileSync(out, JSON.stringify(report, null, 2) + "\n");
  } else if (process.argv[4] === "--guards") {
    assert.notEqual(out, join(import.meta.dirname, "upstream-results.json"));
    prepare();
    const { compareGuards } = await import("./upstream-guards.mjs");
    compareGuards({ pkg, vitest, env, repo, out, revision, json });
  } else if (process.argv[4] === "--self") {
    assert.notEqual(out, join(import.meta.dirname, "upstream-results.json"), "supply a separate output path");
    prepare();
    mkdirSync(join(tmp, ".git"));
    rmSync(join(tmp, "pnpm-workspace.yaml"));
    const { compareSelf } = await import("./upstream-self.mjs");
    compareSelf({ pkg, vitest, env, self, revision, out, useTenkeiFixture, json });
  } else {
    fullComparison();
  }
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
