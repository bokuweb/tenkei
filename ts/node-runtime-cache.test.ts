import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const target = resolve(process.env.CARGO_TARGET_DIR ?? "target");
const cli = join(target, "debug", process.platform === "win32" ? "tenkei.exe" : "tenkei");

test("runtime-gap reuses validated Node executions independently and rejects stale or corrupt evidence", (t) => {
  const work = mkdtempSync(join(tmpdir(), "tenkei-runtime-node-cache-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const cache = join(work, "cache");
  const first = join(work, "first.txt");
  const second = join(work, "second.txt");
  const entry = join(work, "fixture.mjs");
  const untracked = join(work, "untracked-metadata.txt");
  const opaqueMode = join(work, "opaque-mode.txt");
  const packageDirectory = join(work, "node_modules", "cache-probe");
  const manifest = join(packageDirectory, "package.json");
  const preload = fileURLToPath(new URL("./node-input-preload.ts", import.meta.url));
  const wasm = pathToFileURL(join(target, "tenkei-wasm", "tenkei.js")).href;
  const wasmBytes = join(target, "tenkei-wasm", "tenkei_bg.wasm");
  const runtime = new URL("./observation-capture.ts", import.meta.url).href;

  mkdirSync(packageDirectory, { recursive: true });
  writeFileSync(manifest, JSON.stringify({ exports: "./before.mjs" }));
  for (const file of ["before.mjs", "after.mjs"]) writeFileSync(join(packageDirectory, file), "export default true;");
  writeFileSync(first, "first mutation input\n");
  writeFileSync(second, "second mutation input\n");
  writeFileSync(untracked, "initial metadata");
  writeFileSync(opaqueMode, "0");
  writeFileSync(entry, `
    import { closeSync, createReadStream, fstatSync, openSync, readFileSync, writeFileSync } from "node:fs";
    import { basename, dirname, join } from "node:path";
    import probe from "cache-probe";
    import * as wasm from ${JSON.stringify(wasm)};
    import { captureRuntimeEvidence, createRuntimeMutationSwitch } from ${JSON.stringify(runtime)};
    await wasm.default({ module_or_path: readFileSync(${JSON.stringify(wasmBytes)}) });
    const active = process.env.TENKEI_ORACLE_ACTIVE_MUTATION;
    const inputs = { first: ${JSON.stringify(first)}, second: ${JSON.stringify(second)} };
    if (active) {
      for await (const _ of createReadStream(inputs[active], { highWaterMark: 4 })) {}
    }
    function size(path) {
      const fd = openSync(path, "r");
      try { return fstatSync(fd).size; } finally { closeSync(fd); }
    }
    if (active === "first" &&
        (process.env.TENKEI_CACHE_FIXTURE_OPAQUE === "1" || size(${JSON.stringify(opaqueMode)}) > 1)) {
      const fd = openSync(inputs.first, "r");
      try { readFileSync(fd); } finally { closeSync(fd); }
    }
    writeFileSync(join(dirname(process.env.TENKEI_ORACLE_RUNTIME_FILE), "executed.txt"), "fresh execution");
    const key = { law: "cache.fixture", test: "node-cache", route: { kind: "fixed_history", id: "small" } };
    const runtime = createRuntimeMutationSwitch(wasm);
    const actual = [runtime.choose("first", probe, false), runtime.choose("second", true, false)];
    // Descriptor metadata is outside the input recorder's scope.
    if (active === "second") actual.push(size(${JSON.stringify(untracked)}));
    if (process.env.TENKEI_CACHE_FIXTURE_DIVERGE === "1" &&
        basename(dirname(process.env.TENKEI_ORACLE_RUNTIME_FILE)) === "clean-repeat") actual.push(true);
    captureRuntimeEvidence(wasm, runtime, key, actual);
    runtime.free();
    if (!actual.every(Boolean)) {
      console.error("TENKEI_ORACLE_ROUTED_VIOLATION " + JSON.stringify({
        test: key.test, route: key.route, kind: "behavior",
        witness: { law: key.law, checkpoint: "1", path: "/" + actual.indexOf(false) },
      }));
      process.exitCode = 86;
    }
  `);

  const run = (name: string, options: { opaque?: boolean; order?: string[]; diverge?: boolean; audit?: string[]; mismatch?: boolean } = {}) => {
    const output = join(work, name);
    const child = spawnSync(cli, [
      "runtime-gap", "--output", output, "--node-inputs", preload, "--node-cache", cache,
      ...(options.audit ?? []),
      ...(options.order ?? ["first", "second"]).flatMap((site) => ["--site", site]),
      "--", process.execPath, entry,
    ], {
      env: {
        ...process.env,
        TENKEI_CACHE_FIXTURE_OPAQUE: options.opaque ? "1" : "0",
        TENKEI_CACHE_FIXTURE_DIVERGE: options.diverge ? "1" : "0",
      },
      encoding: "utf8",
      timeout: 45_000,
    });
    assert.ifError(child.error);
    assert.equal(child.status, options.diverge || options.mismatch ? 2 : 0, child.stdout + child.stderr);
    const report = JSON.parse(readFileSync(join(output, "report.json"), "utf8"));
    assert.deepEqual(JSON.parse(child.stdout), report);
    assert.equal(report.verdict, options.diverge ? "unattributed_failure" : "passed");
    assert.deepEqual(report.mutants.map(({ verdict }: { verdict: string }) => verdict),
      options.diverge ? ["unattributed_failure", "unattributed_failure"] : ["caught", "caught"]);
    const runs = [...report.baseline, ...report.mutants.map(({ run }: { run: unknown }) => run)];
    for (const run of runs) {
      assert.equal(existsSync(join(output, run.directory, "executed.txt")), run.cache !== "hit");
      assert.ok(existsSync(join(output, run.directory, "runtime.ndjson")));
      assert.ok(existsSync(join(output, run.directory, "node-inputs.ndjson")));
    }
    return { output, caches: runs.map(({ cache }: { cache: string }) => cache), runs };
  };

  const cold = run("cold");
  assert.deepEqual(cold.caches, ["miss", "miss", "miss", "miss"]);
  const coldEvidence = readFileSync(join(cold.output, "mutant-1", "stderr.log"));
  rmSync(cold.output, { recursive: true, force: true });

  const warm = run("warm", { order: ["second", "first"] });
  assert.deepEqual(warm.caches, ["hit", "hit", "hit", "hit"]);
  assert.deepEqual(readFileSync(join(warm.output, "mutant-2", "stderr.log")), coldEvidence);

  writeFileSync(first, "edited first mutation input\n");
  assert.deepEqual(run("partial").caches, ["hit", "hit", "miss", "hit"]);

  writeFileSync(manifest, JSON.stringify({ exports: "./after.mjs" }));
  assert.deepEqual(run("resolution").caches, ["miss", "miss", "miss", "miss"]);

  writeFileSync(untracked, "changed descriptor metadata has a different size");
  writeFileSync(opaqueMode, "opaque");
  const audit = run("audit", { audit: ["--audit-sample", "100", "--audit-seed", "17"], mismatch: true });
  assert.deepEqual(audit.caches, ["audited", "audited", "audited", "audited"]);
  assert.deepEqual(audit.runs.map((run: { cache_audit: { outcome: string } }) => run.cache_audit.outcome),
    ["matched", "matched", "inconclusive", "mismatch"]);
  assert.equal(audit.runs[2].node_inputs.status, "incomplete");
  assert.equal(audit.runs[2].cache_audit.quarantined, false);
  const mismatch = audit.runs[3].cache_audit;
  assert.equal(mismatch.quarantined, true);
  assert.notDeepEqual(readFileSync(join(audit.output, mismatch.cached_directory, "runtime.ndjson")),
    readFileSync(join(audit.output, "mutant-2", "runtime.ndjson")));
  writeFileSync(opaqueMode, "0");
  assert.deepEqual(run("quarantined").caches, ["hit", "hit", "hit", "miss"]);

  const entries = readdirSync(cache, { withFileTypes: true }).filter((entry) =>
    entry.isFile() && /^[a-f0-9]{64}$/.test(entry.name));
  assert.ok(entries.length >= 4);
  for (const entry of entries) writeFileSync(join(cache, entry.name), "corrupt fixture\n");
  assert.deepEqual(run("corrupt").caches, ["miss", "miss", "miss", "miss"]);

  const incomplete = run("incomplete", { opaque: true });
  assert.equal(incomplete.runs[2].node_inputs.status, "incomplete");
  assert.equal(incomplete.caches[2], "miss");
  const repeated = run("incomplete-repeat", { opaque: true });
  assert.equal(repeated.runs[2].node_inputs.status, "incomplete");
  assert.equal(repeated.caches[2], "miss");

  assert.deepEqual(run("diverged", { diverge: true }).caches, ["miss", "miss", "miss", "miss"]);
  assert.deepEqual(run("diverged-repeat", { diverge: true }).caches, ["miss", "miss", "miss", "miss"]);
});
