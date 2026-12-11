import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setImmediate } from "node:timers/promises";
import test from "node:test";
import { pathToFileURL } from "node:url";

import { encodeOracleData } from "./data.ts";
import type { Json } from "./index.ts";
import { calibrateRuntimeCallBudgets } from "./mutation.ts";
import type { RuntimeEvidence } from "./mutation.ts";
import {
  captureRuntimeEvidence, captureRuntimeProgress, createRuntimeMutationSwitch, withRuntimeCallBudget,
  withRuntimeDescendant,
} from "./observation-capture.ts";
import { encodeObservationEvidence } from "./observation.ts";
import type { ObservationRoute } from "./observation.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

const route: ObservationRoute = {
  law: "todo.unique_ids",
  test: "todo-observations",
  route: { kind: "fixed_history", id: "todo-lifecycle" },
};

test("Wasm produces a canonical digest without exposing the observations", () => {
  const digest = (trace: Parameters<typeof encodeObservationEvidence>[2]) =>
    encodeObservationEvidence(wasm, route, trace);
  const baseline: Json[] = [{ status: "ready", item: "fixture" }, { status: "added" }];
  const encoded = digest(baseline);
  const canonical = '[{"item":"fixture","status":"ready"},{"status":"added"}]';
  assert.deepEqual(JSON.parse(encoded), {
    key: route,
    digest: createHash("sha256").update(canonical).digest("hex"),
  });
  assert.equal(digest([{ item: "fixture", status: "ready" }, baseline[1]]), encoded);
  assert.notEqual(digest([...baseline].reverse()), encoded);
  assert.throws(() => digest([]), /nonempty trace/);
  assert.throws(() => digest([NaN]), /cannot preserve/);
  assert.throws(() => digest([-0]), /negative zero/);
  assert.notEqual(digest([encodeOracleData(-0)]), digest([encodeOracleData(0)]));
});

test("Node route capture carries real clock use into Wasm without changing observations", async () => {
  const output = mkdtempSync(join(tmpdir(), "tenkei-clock-evidence-"));
  const destination = join(output, "capture.jsonl");
  const captureEnv = "TENKEI_ORACLE_RUNTIME_FILE";
  const previous = process.env[captureEnv];
  process.env[captureEnv] = destination;
  const site = "todo.duplicate.skip";

  try {
    for (const readClock of [false, true]) {
      const runtime = createRuntimeMutationSwitch(wasm);
      try {
        const actual = withRuntimeCallBudget(runtime, route, () => {
          if (readClock) Date.now();
          runtime.choose(site, true, false);
          return [{ status: "added" }];
        });
        Date.now();
        captureRuntimeEvidence(wasm, runtime, route, actual);
      } finally {
        runtime.free();
      }
    }

    const runtime = createRuntimeMutationSwitch(wasm);
    try {
      const observation: PromiseLike<Json[]> = {
        then(resolve, reject) {
          return setImmediate().then(() => {
            Date.now();
            runtime.choose(site, true, false);
            return [{ status: "added" }];
          }).then(resolve, reject);
        },
      };
      await captureRuntimeProgress(wasm, runtime, route, () => observation);
    } finally {
      runtime.free();
    }

    const rows: RuntimeEvidence[] = readFileSync(destination, "utf8").trimEnd()
      .split("\n").map((row) => JSON.parse(row));
    assert.equal(rows.length, 3);
    const [clean, clockedSync, clockedAsync] = rows;
    assert.equal(clean.clocked, undefined);
    assert.equal(clockedSync.clocked, true);
    assert.equal(clockedAsync.clocked, true);
    assert.ok(rows.every((row) => row.observation.digest === clean.observation.digest));
    assert.equal(calibrateRuntimeCallBudgets(wasm, site, [clean], [clean]).length, 1);
    const [physical] = calibrateRuntimeCallBudgets(wasm, site, [clockedSync], [clockedSync]);
    assert.equal(physical?.baseline, "clocked");
  } finally {
    if (previous === undefined) delete process.env[captureEnv];
    else process.env[captureEnv] = previous;
    rmSync(output, { recursive: true, force: true });
  }
});

test("Node keeps earlier clock use in a shared cutoff receipt and ignores cleanup after the cut", () => {
  const output = mkdtempSync(join(tmpdir(), "tenkei-test-call-"));
  const active = "todo.scan.stop";
  const plan = { law: route.law, test: route.test, active_site: active, limit: 3 };
  const planFile = join(output, "plan.json");
  const cutoffRoute: ObservationRoute = { ...route, route: { kind: "fixed_history", id: "next" } };

  try {
    for (const clocked of [false, true]) {
      const cut = join(output, `clocked-${clocked}.ndjson`);
      const capture = join(output, `clocked-${clocked}-capture.ndjson`);
      writeFileSync(planFile, JSON.stringify(plan));
      const child = spawnSync(process.execPath, ["--input-type=module", "--eval", `
        import assert from 'node:assert/strict';
        import { readFileSync, writeFileSync } from 'node:fs';
        import {
          captureRuntimeEvidence, createRuntimeMutationSwitch, withRuntimeCallBudget,
        } from ${JSON.stringify(new URL("./observation-capture.ts", import.meta.url).href)};
        import * as wasm from ${JSON.stringify(pathToFileURL(resolve(directory, "tenkei.js")).href)};
        await wasm.default({ module_or_path: readFileSync(${JSON.stringify(resolve(directory, "tenkei_bg.wasm"))}) });

        const active = ${JSON.stringify(active)};
        const route = ${JSON.stringify(route)};
        const first = createRuntimeMutationSwitch(wasm);
        const observations = withRuntimeCallBudget(first, route, () => {
          if (${clocked}) Date.now();
          assert.equal(first.choose(active, true, false), false);
          assert.equal(first.choose('visit', true, true), true);
          return [{ status: 'added' }];
        });
        captureRuntimeEvidence(wasm, first, route, observations);
        first.free();

        const other = createRuntimeMutationSwitch(wasm);
        withRuntimeCallBudget(other, { ...route, test: 'different-test' }, () => {
          for (let index = 0; index < 4; index++) other.choose('visit', true, true);
        });
        other.free();

        const planPath = process.env.TENKEI_ORACLE_CALL_BUDGET_FILE;
        const originalPlan = readFileSync(planPath, 'utf8');
        const independentPath = planPath + '.independent';
        writeFileSync(independentPath, originalPlan);
        process.env.TENKEI_ORACLE_CALL_BUDGET_FILE = independentPath;
        const independent = createRuntimeMutationSwitch(wasm);
        withRuntimeCallBudget(independent, route, () => {
          for (let index = 0; index < 3; index++) independent.choose('visit', true, true);
        });
        independent.free();
        process.env.TENKEI_ORACLE_CALL_BUDGET_FILE = planPath;

        writeFileSync(planPath, JSON.stringify({ ...JSON.parse(originalPlan), limit: 5 }));
        const changed = createRuntimeMutationSwitch(wasm);
        assert.throws(() => withRuntimeCallBudget(changed, route, () => {}), /budget changed/);
        changed.free();
        writeFileSync(planPath, originalPlan);

        const second = createRuntimeMutationSwitch(wasm);
        withRuntimeCallBudget(second, ${JSON.stringify(cutoffRoute)}, () => {
          assert.equal(second.choose('visit', true, true), true);
          try {
            second.choose('visit', true, true);
          } finally {
            Date.now();
          }
        });
      `], {
        encoding: "utf8", timeout: 5_000,
        env: {
          ...process.env,
          TENKEI_ORACLE_ACTIVE_MUTATION: active,
          TENKEI_ORACLE_CALL_BUDGET_FILE: planFile,
          TENKEI_ORACLE_CALL_CUT_FILE: cut,
          TENKEI_ORACLE_RUNTIME_FILE: capture,
        },
      });
      assert.ifError(child.error);
      assert.equal(child.status, 87, child.stderr);
      const evidence: RuntimeEvidence = JSON.parse(readFileSync(capture, "utf8"));
      assert.deepEqual(evidence.observation.key, route);
      assert.equal(evidence.clocked, clocked || undefined);
      assert.deepEqual(evidence.sites[active], { evaluations: 1, infections: 1, original_true: 1 });
      assert.deepEqual(JSON.parse(readFileSync(cut, "utf8")), {
        pid: child.pid,
        cut: { key: cutoffRoute, active_site: active, limit: 3, evaluations: 4, selected_infections: 1 },
        ...(clocked ? { clocked } : {}),
      });
    }
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
});

test("Node preserves the application result when a descendant snapshot is missing or misattributed", async () => {
  const runtime = createRuntimeMutationSwitch(wasm);
  const contextVariable = "TENKEI_ORACLE_DESCENDANT_CONTEXT";

  try {
    let directory = "";
    const value = { status: "done" };
    const missing = await withRuntimeDescendant(runtime, route, async (env) => {
      directory = JSON.parse(env[contextVariable]!).directory;
      return value;
    });
    assert.strictEqual(missing.value, value);
    assert.equal(missing.telemetry, "missing");
    assert.throws(() => readFileSync(join(directory, "counts.json")), { code: "ENOENT" });

    const invalid = withRuntimeDescendant(runtime, route, (env) => {
      const { directory, owner } = JSON.parse(env[contextVariable]!);
      writeFileSync(join(directory, "counts.json"), JSON.stringify({
        owner: { ...owner, token: owner.token + "-from-another-launch" },
        counts: runtime.descendantCounts(),
      }));
      return value;
    });
    assert.strictEqual(invalid.value, value);
    assert.equal(invalid.telemetry, "invalid");

    const observations = encodeObservationEvidence(wasm, route, [{ status: "done" }]);
    assert.deepEqual(JSON.parse(runtime.evidence(observations)).sites, {});
    assert.throws(() => withRuntimeDescendant(runtime, { ...route, test: "other" }, () => value), /different observation route/);

    const error = new Error("application failure");
    assert.throws(() => withRuntimeDescendant(runtime, route, () => { throw error; }), (caught) => caught === error);
    await assert.rejects(withRuntimeDescendant(runtime, route, async () => { throw error; }), (caught) => caught === error);
  } finally {
    runtime.free();
  }
});

test("An unbounded switch keeps its legacy multi-route observation capture", () => {
  const output = mkdtempSync(join(tmpdir(), "tenkei-unbounded-capture-"));
  const destination = join(output, "capture.ndjson");
  const captureEnv = "TENKEI_ORACLE_RUNTIME_FILE";
  const previous = process.env[captureEnv];
  process.env[captureEnv] = destination;
  const runtime = createRuntimeMutationSwitch(wasm);
  const other = { ...route, test: "second" };
  try {
    captureRuntimeEvidence(wasm, runtime, route, [{ status: "one" }]);
    captureRuntimeEvidence(wasm, runtime, other, [{ status: "two" }]);
    const rows = readFileSync(destination, "utf8").trim().split("\n").map((line) => JSON.parse(line));
    assert.deepEqual(rows.map((entry) => entry.observation.key), [route, other]);
    assert.throws(() => withRuntimeDescendant(runtime, route, () => undefined), /different observation route/);
  } finally {
    runtime.free();
    if (previous === undefined) delete process.env[captureEnv];
    else process.env[captureEnv] = previous;
    rmSync(output, { recursive: true, force: true });
  }
});

test("Node issues a clocked parent cutoff from a completed process or Worker batch", () => {
  const output = mkdtempSync(join(tmpdir(), "tenkei-descendant-cut-"));
  const plan = join(output, "plan.json");
  const observations = join(output, "observations.ndjson");
  const active = "todo.scan.stop";
  const setup = `
    import assert from "node:assert/strict";
    import { readFileSync } from "node:fs";
    import {
      captureRuntimeDescendantCounts, createRuntimeMutationSwitch, withRuntimeCallBudget, withRuntimeDescendant,
    } from ${JSON.stringify(new URL("./observation-capture.ts", import.meta.url).href)};
    import * as wasm from ${JSON.stringify(pathToFileURL(resolve(directory, "tenkei.js")).href)};
    await wasm.default({ module_or_path: readFileSync(${JSON.stringify(resolve(directory, "tenkei_bg.wasm"))}) });
  `;
  const descendant = `${setup}
    const active = ${JSON.stringify(active)};
    assert.equal(process.env.TENKEI_ORACLE_ACTIVE_MUTATION, active);
    for (const name of [
      "TENKEI_ORACLE_CALL_BUDGET_FILE", "TENKEI_ORACLE_CALL_CUT_FILE", "TENKEI_ORACLE_RUNTIME_FILE",
      "TENKEI_ORACLE_OBSERVATIONS_FILE", "TENKEI_ORACLE_PROGRESS_PLAN_FILE", "TENKEI_ORACLE_PROGRESS_CUT_FILE",
    ]) assert.equal(process.env[name], undefined);
    assert.equal(process.env.TENKEI_ORACLE_RUNTIME_SITES, active);

    const runtime = createRuntimeMutationSwitch(wasm);
    assert.equal(runtime.choose(active, true, false), false);
    assert.equal(runtime.choose(active, true, false), false);
    assert.equal(captureRuntimeDescendantCounts(runtime), true);
    assert.equal(captureRuntimeDescendantCounts(runtime), false);
    runtime.free();
  `;

  try {
    writeFileSync(plan, JSON.stringify([{ key: route, active_site: active, limit: 2 }]));
    for (const mode of ["process", "worker"] as const) {
      const receipt = join(output, `${mode}.json`);
      const parent = spawnSync(process.execPath, ["--input-type=module", "--eval", `${setup}
        import { spawnSync } from "node:child_process";
        import { once } from "node:events";
        import { Worker } from "node:worker_threads";

        const route = ${JSON.stringify(route)};
        const descendant = ${JSON.stringify(descendant)};
        const runtime = createRuntimeMutationSwitch(wasm);
        process.env.TENKEI_ORACLE_ACTIVE_MUTATION = "different-selector";
        const launchProcess = (env) => {
          const child = spawnSync(process.execPath, ["--input-type=module", "--eval", descendant], {
            env, encoding: "utf8", timeout: 5000,
          });
          assert.ifError(child.error);
          assert.equal(child.status, 0, child.stderr);
        };
        const launchWorker = async (env) => {
          const worker = new Worker(new URL("data:text/javascript," + encodeURIComponent(descendant)), { env });
          const [status] = await once(worker, "exit");
          assert.equal(status, 0);
        };
        const launch = ${JSON.stringify(mode)} === "process" ? launchProcess : launchWorker;
        await withRuntimeCallBudget(runtime, route, () => {
          process.env.TENKEI_ORACLE_CALL_CUT_FILE += ".different";
          runtime.choose("visit", true, true);
          return withRuntimeDescendant(runtime, route, launch);
        });
        throw new Error("Expected parent cutoff");
      `], {
        env: {
          ...process.env,
          TENKEI_ORACLE_ACTIVE_MUTATION: active,
          TENKEI_ORACLE_RUNTIME_SITES: active,
          TENKEI_ORACLE_CALL_BUDGET_FILE: plan,
          TENKEI_ORACLE_CALL_CUT_FILE: receipt,
          TENKEI_ORACLE_RUNTIME_FILE: observations,
          TENKEI_ORACLE_OBSERVATIONS_FILE: observations,
          TENKEI_ORACLE_PROGRESS_PLAN_FILE: observations,
          TENKEI_ORACLE_PROGRESS_CUT_FILE: observations,
        },
        encoding: "utf8",
        timeout: 10_000,
      });
      assert.ifError(parent.error);
      assert.equal(parent.status, 87, parent.stderr);
      assert.deepEqual(JSON.parse(readFileSync(receipt, "utf8")), {
        pid: parent.pid,
        cut: { key: route, active_site: active, limit: 2, evaluations: 3, selected_infections: 1 },
        clocked: true,
      });
      assert.throws(() => readFileSync(receipt + ".different"), { code: "ENOENT" });
    }
    assert.throws(() => readFileSync(observations), { code: "ENOENT" });
  } finally {
    rmSync(output, { recursive: true, force: true });
  }
});
