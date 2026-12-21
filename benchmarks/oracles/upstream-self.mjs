import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

export function compareSelf({ pkg, vitest, env, self, revision, out, useTenkeiFixture, json }) {
  const options = { cwd: pkg, env: { ...env, ORACLE_SEED: "42" }, stdio: "inherit", timeout: 3600000 };
  const args = [self, "--config", "inventory.mjs"];
  execFileSync(process.execPath, [vitest, "list", ...args, "--json=names.json"], options);
  const names = json(join(pkg, "names.json")).map(t => t.name.replace(" > ", " "));
  assert.equal(names.length, 877);
  assert.equal(new Set(names).size, names.length);
  const selector = process.argv[5];
  let selected;
  if (selector === "--remaining") {
    const prior = json(join(import.meta.dirname, "upstream-results.json"));
    assert.equal(prior.revision, revision);
    const done = prior.children.tanstack[self].selected;
    assert.deepEqual(done, prior.children.tenkei[self].selected);
    selected = names.filter(name => !done.includes(name));
    assert.equal(selected.length, names.length - done.length);
  } else if (selector === "--recheck") {
    const prior = json(join(import.meta.dirname, "upstream-self-results.json"));
    assert.equal(prior.revision, revision);
    selected = prior.rows.filter(row => row.recheck).map(row => row.name);
    assert.equal(new Set(selected).size, selected.length);
    assert.ok(selected.every(name => names.includes(name)));
  } else {
    const filter = new RegExp(selector ?? "");
    selected = names.filter(name => filter.test(name));
  }
  assert.ok(selected.length, "no matching self-checks");
  mkdirSync(dirname(out), { recursive: true });
  const rows = [];
  while (rows.length < selected.length) {
    const start = rows.length;
    // Each seeded test can spend ten minutes shrinking a failure in child processes.
    const next = selected.slice(start, start + 25);
    const seeded = next.findIndex(name => /^self-oracle\.framework (fixed seed|random seed)/.test(name));
    const batch = seeded < 0 ? next : next.slice(0, seeded || 5);
    const pattern = "^(" + batch.map(name => name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|") + ")$";
    const results = {};
    for (const engine of ["tanstack", "tenkei"]) {
      const report = engine + "-" + start + ".json";
      const restore = engine === "tenkei" ? useTenkeiFixture() : undefined;
      const run = spawnSync(process.execPath, [vitest, "run", ...args, "-t", pattern,
        "--reporter=json", "--outputFile=" + report], options);
      restore?.();
      assert.ok([0, 1].includes(run.status), run.error?.message ?? run.signal);
      const suites = json(join(pkg, report)).testResults;
      assert.equal(suites.length, 1);
      const tests = suites[0].assertionResults;
      assert.equal(tests.length, names.length);
      const active = tests.filter(t => t.status === "passed" || t.status === "failed");
      assert.deepEqual(active.map(t => t.fullName).sort(), [...batch].sort());
      assert.equal(run.status, Number(active.some(t => t.status === "failed")));
      results[engine] = new Map(active.map(t => [t.fullName, t]));
    }
    for (const name of batch) {
      const tenkei = results.tenkei.get(name);
      const tanstack = results.tanstack.get(name);
      const row = { name, tanstack: tanstack.status, tenkei: tenkei.status };
      if (/^self-oracle\.framework (fixed seed|random seed)/.test(name)) {
        row.durationMs = { tanstack: Math.round(tanstack.duration), tenkei: Math.round(tenkei.duration) };
      }
      const replay = /\{ seed: (-?\d+), path: "([0-9:]+)"/.exec(tenkei.failureMessages[0]);
      if (replay) row.parentReplay = { seed: Number(replay[1]), path: replay[2] };
      rows.push(row);
    }
    writeFileSync(out, JSON.stringify({ revision, seed: 42, collected: names.length, selected: selected.length, rows }, null, 2) + "\n");
  }
}
