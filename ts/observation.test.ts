import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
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
