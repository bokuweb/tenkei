import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

import { encodeOracleData } from "./data.ts";
import type { Json } from "./index.ts";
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
