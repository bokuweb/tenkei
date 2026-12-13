import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test, { type TestContext } from "node:test";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";

import { withPreloadedEsmDescendant } from "./esm-descendant-plan.ts";
import { createRuntimeMutationSwitch } from "./observation-capture.ts";
import type { ObservationRoute } from "./observation.ts";

const wasmDirectory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasmUrl = pathToFileURL(join(wasmDirectory, "tenkei.js")).href;
const wasmPath = join(wasmDirectory, "tenkei_bg.wasm");
const wasm = await import(wasmUrl);
await wasm.default({ module_or_path: readFileSync(wasmPath) });

const route: ObservationRoute = {
  law: "strict.equality", test: "preloaded-child", route: { kind: "fixed_history", id: "node-entry" },
};
const site = "entry.equal";

function fixture(t: TestContext) {
  const directory = mkdtempSync(join(tmpdir(), "tenkei esm "));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const write = (name: string, source: string) => {
    const path = join(directory, name);
    writeFileSync(path, source);
    return path;
  };
  const comparison = "export const equal = (left, right) => left === right;\n";
  const path = write("equal.mjs", comparison);
  const plan = { wasmDirectory, targets: [{ path, sites: [{ id: site, line: 1, column: comparison.indexOf("===") + 1 }] }] };
  return { directory, write, plan };
}

test("preloads a static dependency and publishes its counts on explicit success exit", (t) => {
  const { write, plan, directory } = fixture(t);
  const entry = write("entry.mjs", `
    import { equal } from "./equal.mjs";
    process.stdout.write(String(equal(1, 1)));
    process.exit(0);
  `);
  const runtime = createRuntimeMutationSwitch(wasm);
  t.after(() => runtime.free());
  const result = withPreloadedEsmDescendant(runtime, route, plan, (env) =>
    execFileSync(process.execPath, [entry], { env, cwd: directory, encoding: "utf8", timeout: 5000 }));
  assert.deepEqual(result, { value: "true", telemetry: "captured" });
  assert.deepEqual(runtime.count(site), { evaluations: 1, infections: 1, original_true: 1 });
});

test("a Worker claims the plan once and its nested Worker inherits no mutation", async (t) => {
  const { write, plan } = fixture(t);
  write("nested.mjs", `
    import { parentPort } from "node:worker_threads";
    import { equal } from "./equal.mjs";
    parentPort.postMessage(equal(1, 1));
  `);
  const entry = write("worker.mjs", `
    import { once } from "node:events";
    import { parentPort, Worker } from "node:worker_threads";
    import { equal } from "./equal.mjs";
    const [ordinary] = await once(new Worker(new URL("./nested.mjs", import.meta.url)), "message");
    parentPort.postMessage([equal(1, 1), ordinary]);
    process.exit(0);
  `);
  const prior = process.env.TENKEI_ORACLE_ACTIVE_MUTATION;
  process.env.TENKEI_ORACLE_ACTIVE_MUTATION = site;
  const runtime = createRuntimeMutationSwitch(wasm);
  if (prior === undefined) delete process.env.TENKEI_ORACLE_ACTIVE_MUTATION;
  else process.env.TENKEI_ORACLE_ACTIVE_MUTATION = prior;
  t.after(() => runtime.free());

  const result = await withPreloadedEsmDescendant(runtime, route, plan, async (env, signal, args) => {
    const worker = new Worker(entry, { env, execArgv: [...args] });
    const stop = () => { void worker.terminate(); };
    signal.addEventListener("abort", stop, { once: true });
    try {
      let value: unknown;
      worker.once("message", (message) => { value = message; });
      const [code] = await once(worker, "exit");
      assert.equal(code, 0);
      return value;
    } finally {
      signal.removeEventListener("abort", stop);
      await worker.terminate();
    }
  });
  assert.deepEqual(result, { value: [false, true], telemetry: "captured" });
  assert.deepEqual(runtime.count(site), { evaluations: 1, infections: 1, original_true: 1 });
});

test("an inherited preload with no plan leaves native Node APIs untouched", (t) => {
  const { write } = fixture(t);
  const probe = write("probe.mjs", "globalThis.originalApis = [Date.now, process.hrtime, globalThis.setTimeout];");
  const entry = write("unmanaged.mjs", `
    import assert from "node:assert/strict";
    assert.deepEqual([Date.now, process.hrtime, globalThis.setTimeout], globalThis.originalApis);
  `);
  const flags = [
    `--import=${pathToFileURL(probe).href}`,
    `--import=${new URL("./esm-descendant-preload.ts", import.meta.url).href}`,
  ];
  const child = spawnSync(process.execPath, [...flags, entry], { encoding: "utf8", timeout: 5000 });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stderr);
});

test("rejects an unloaded plan while preserving a failing application's own exit status", (t) => {
  const { write, plan } = fixture(t);
  const runtime = createRuntimeMutationSwitch(wasm);
  t.after(() => runtime.free());
  const exit = (entry: string) => withPreloadedEsmDescendant(runtime, route, plan, (env, _, args) => {
    const child = spawnSync(process.execPath, [...args, entry], { env, encoding: "utf8", timeout: 5000 });
    assert.ifError(child.error);
    return { status: child.status, stderr: child.stderr };
  });
  const missing = exit(write("missing.mjs", "process.exit(0);"));
  assert.equal(missing.value.status, 1);
  assert.match(missing.value.stderr, /targets did not load/);
  assert.equal(missing.telemetry, "missing");
  const failed = exit(write("failed.mjs", 'import "./equal.mjs"; process.exit(19);'));
  assert.equal(failed.value.status, 19);
  assert.equal(failed.telemetry, "missing");
});

test("a preloaded child stops at the launch owner's comparison limit", (t) => {
  const { write, plan, directory } = fixture(t);
  const entry = write("loop.mjs", 'import { equal } from "./equal.mjs"; for (;;) equal(1, 1);');
  const limit = 3;
  const budget = write("budget.json", JSON.stringify([{ key: route, active_site: site, limit }]));
  const receipt = join(directory, "receipt.json");
  const parent = spawnSync(process.execPath, ["--input-type=module", "--eval", `
    import { execFileSync } from "node:child_process";
    import { readFileSync } from "node:fs";
    import { withPreloadedEsmDescendant } from ${JSON.stringify(new URL("./esm-descendant-plan.ts", import.meta.url).href)};
    import { createRuntimeMutationSwitch, withRuntimeCallBudget } from ${JSON.stringify(new URL("./observation-capture.ts", import.meta.url).href)};
    import * as wasm from ${JSON.stringify(wasmUrl)};
    await wasm.default({ module_or_path: readFileSync(${JSON.stringify(wasmPath)}) });
    const runtime = createRuntimeMutationSwitch(wasm);
    const route = ${JSON.stringify(route)};
    withRuntimeCallBudget(runtime, route, () =>
      withPreloadedEsmDescendant(runtime, route, ${JSON.stringify(plan)}, (env, _, args) =>
        execFileSync(process.execPath, [...args, ${JSON.stringify(entry)}], { env, encoding: "utf8", timeout: 5000 })));
  `], {
    env: { ...process.env, TENKEI_ORACLE_ACTIVE_MUTATION: site,
      TENKEI_ORACLE_CALL_BUDGET_FILE: budget, TENKEI_ORACLE_CALL_CUT_FILE: receipt },
    encoding: "utf8",
    timeout: 10_000,
  });
  assert.ifError(parent.error);
  assert.equal(parent.status, 87, parent.stderr);
  assert.deepEqual(JSON.parse(readFileSync(receipt, "utf8")), {
    pid: parent.pid, clocked: true,
    cut: { key: route, active_site: site, limit, evaluations: limit + 1, selected_infections: limit },
  });
});
