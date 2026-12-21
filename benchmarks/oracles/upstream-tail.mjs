import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

export function compareTail({ prior, pkg, vitest, env, repo, out, json, self, cli, deps }) {
  const listing = json(join(pkg, "listing.json"));
  const files = Object.keys(prior.counts);
  const gaps = files.filter(f => f.startsWith("oracle-gaps/") && !(f in prior.gaps.upstream));
  const tooling = files.filter(f => f.startsWith("tests/") && f !== self && f !== cli && !(f in prior.tanstack.results));
  const section = process.argv[5] ?? "all";
  assert.ok(["all", "gaps", "tooling", "e2e", "fast", "retry"].includes(section));
  const e2e = "oracle-gaps/gap-report-oracle.property.test.mjs";
  const entry = join(repo, "npm/dist/npm/vitest.js");
  const childEnv = { ...env, ORACLE_SEED: "42", GAP_E2E_SHRINKS: "0", PATH: join(deps, ".bin") + ":" + env.PATH };
  execFileSync(process.execPath, [join(pkg, "node_modules/vite/bin/vite.js"), "build"], { cwd: pkg, env: childEnv });
  function buildId() {
    const dir = join(repo, "npm/dist");
    const hash = createHash("sha256");
    for (const name of readdirSync(dir, { recursive: true }).sort()) {
      if (/\.(?:c?js|wasm)$/.test(name)) hash.update(name).update(readFileSync(join(dir, name)));
    }
    return hash.digest("hex");
  }
  const runId = { tenkeiBuild: buildId(), revision: prior.revision, seed: 42, e2eShrinks: 0, node: process.version,
    vite: json(join(deps, "vite/package.json")).version, vitest: json(join(deps, "vitest/package.json")).version };
  const result = existsSync(out) ? json(out) : { ...runId, files: {} };
  const { files: saved, retries, ...metadata } = result;
  assert.ok(section === "retry" ? !Object.keys(saved).length : !retries);
  assert.deepEqual(metadata, runId);
  assert.ok(saved);
  mkdirSync(dirname(out), { recursive: true });
  let serial = 0;
  function run(file, engine, pattern) {
    const report = join(pkg, "run-" + serial++ + ".json");
    const args = [vitest, "run", file, "--config", "inventory.mjs", "--reporter=json", "--outputFile=" + report];
    if (pattern) args.push("-t", pattern);
    const child = spawnSync(process.execPath, args, {
      cwd: pkg, env: childEnv, timeout: file === e2e ? 4_600_000 : 3600000, stdio: ["ignore", "ignore", "inherit"],
    });
    assert.ok([0, 1].includes(child.status), child.error?.message ?? child.signal);
    const suites = json(report).testResults;
    assert.equal(suites.length, 1);
    const active = suites[0].assertionResults.filter(t => ["passed", "failed"].includes(t.status));
    const titles = listing.filter(t => t.file === join(pkg, file)).map(t => file.startsWith("oracle-gaps/") ? t.name.replace(" > ", " ") : t.name.replaceAll(" > ", " "));
    const expected = pattern ? titles.filter(t => new RegExp(pattern).test(t)) : titles;
    assert.deepEqual(active.map(t => t.fullName).sort(), expected.sort(), suites[0].message || file);
    const failed = active.filter(t => t.status === "failed");
    assert.equal(child.status, Number(failed.length > 0));
    console.log(file, engine, active.length, failed.length);
    for (const t of failed.slice(0, 2)) console.log(t.failureMessages[0]?.slice(0, 700));
    return { executed: active.length, failed: failed.map(t => t.fullName) };
  }
  function save(file, data) {
    result.files[file] = data;
    checkpoint();
  }
  function checkpoint() {
    assert.equal(buildId(), runId.tenkeiBuild, "Tenkei changed during measurement");
    writeFileSync(out + ".tmp", JSON.stringify(result, null, 2) + "\n");
    renameSync(out + ".tmp", out);
  }
  if (section === "all" || section === "tooling") {
    for (const file of tooling) save(file, { upstream: run(file, "upstream") });
    const file = "tests/package.test.ts";
    const pattern = "prunes each|packs only|installs with npm";
    const upstream = run(file, "upstream", pattern);
    const tap = execFileSync(process.execPath, ["--test", "--test-reporter=tap",
      join(import.meta.dirname, "upstream-package.test.mjs")], { cwd: repo, env: childEnv, encoding: "utf8" });
    const ported = [...tap.matchAll(/^ok \d+ - (.+)$/gm)].map(m => m[1]);
    const originals = listing.filter(t => t.file === join(pkg, file) && new RegExp(pattern).test(t.name));
    assert.deepEqual(ported.sort(), originals.map(t => t.name.split(" > ").at(-1)).sort());
    save(file, { upstream, ported: { executed: ported.length, failed: [] } });
    // Keep the CLI and its internal helpers. Replace the framework used by nested fixtures.
    writeFileSync(join(pkg, "dist/esm/index.js"), "export * from " + JSON.stringify(entry) + ";\n");
    for (const file of tooling) save(file, { ...result.files[file], sharedTools: run(file, "sharedTools") });
    if (section === "all") execFileSync(process.execPath, [join(pkg, "node_modules/vite/bin/vite.js"), "build"], { cwd: pkg, env: childEnv });
  }
  if (section === "tooling") return;
  for (const file of gaps) {
    if (["e2e", "retry"].includes(section) && file !== e2e) continue;
    if (section === "fast" && file === e2e) continue;
    if (file !== e2e && result.files[file]?.tenkei?.executed === prior.counts[file] &&
        result.files[file]?.upstream?.executed === prior.counts[file]) continue;
    const path = join(pkg, file);
    const source = readFileSync(path, "utf8");
    const changed = source.replaceAll(/'\.\.\/src\/(index\.js|oracle-property(?:\.ts)?)'/g, () => JSON.stringify(entry));
    assert.notEqual(source, changed);
    if (file !== e2e) {
      const upstream = run(file, "upstream");
      writeFileSync(path, changed);
      save(file, { upstream, tenkei: run(file, "tenkei") });
      writeFileSync(path, source);
      continue;
    }
    const names = listing.filter(t => t.file === path).map(t => t.name.replace(" > ", " "));
    assert.equal(new Set(names).size, prior.counts[file]);
    const exact = selected => "^(" + selected.map(n => n.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|") + ")$";
    if (section === "retry") {
      const initial = json(process.argv[6]);
      assert.equal(initial.revision, prior.revision);
      assert.equal(initial.seed, runId.seed);
      const failures = new Set(initial.files[file].batches.flatMap(b =>
        [...b.upstream.failed, ...b.tenkei.failed]));
      assert.ok(failures.size > 0);
      result.retries ??= {};
      for (const name of failures) {
        assert.ok(names.includes(name));
        if (result.retries[name]) continue;
        const pattern = exact([name]);
        writeFileSync(path, source);
        const upstream = run(file, "upstream", pattern);
        writeFileSync(path, changed);
        const tenkei = run(file, "tenkei", pattern);
        assert.equal(upstream.executed, 1);
        assert.equal(tenkei.executed, 1);
        result.retries[name] = { upstream, tenkei };
        checkpoint();
      }
      return;
    }
    const data = result.files[file] ?? { batches: [] };
    const size = 5;
    for (let i = 0; i < names.length; i += size) {
      const selected = names.slice(i, i + size);
      const batch = data.batches[i / size] ??= { selected };
      assert.deepEqual(batch.selected, selected);
      const pattern = exact(selected);
      for (const engine of ["upstream", "tenkei"]) {
        if (batch[engine]) {
          assert.equal(batch[engine].executed, selected.length);
          continue;
        }
        writeFileSync(path, engine === "upstream" ? source : changed);
        console.log("E2E", i, engine, selected[0]);
        batch[engine] = run(file, engine, pattern);
        assert.equal(batch[engine].executed, selected.length);
        save(file, data);
      }
    }
    assert.equal(data.batches.length, Math.ceil(names.length / size));
    for (const key of ["upstream", "tenkei"]) {
      data[key] = { executed: data.batches.reduce((n, b) => n + b[key].executed, 0),
        failed: data.batches.flatMap(b => b[key].failed) };
      assert.equal(data[key].executed, names.length);
    }
    save(file, data);
  }
}
