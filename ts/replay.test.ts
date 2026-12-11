import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { replay, replayCounterexample } from "./index.ts";
import type { OracleBindings } from "./index.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
const bindings: OracleBindings = wasm;

function trace(...values: number[]): string {
  return JSON.stringify({
    "#meta": { format: "ITF", status: "ok" },
    states: values.map((value, command) => ({ command, observation: { value } })),
  });
}

test("observations capture each step even when the driver reuses one object", async () => {
  const reused = { value: 0 };
  const results = await replay(bindings, "counter", trace(0, 1), (command) => {
    assert.equal(typeof command, "number");
    reused.value = command as number;
    return reused;
  });
  assert.deepEqual(results, { steps: 1, mismatch: null });
});

test("a later matching observation cannot erase a prior mismatch", async () => {
  const reused = { value: 0 };
  const results = await replay(bindings, "counter", trace(1, 1), (command) => {
    reused.value = command === 0 ? 2 : 1;
    return reused;
  });
  assert.deepEqual(results.mismatch, {
    law: "counter", step: 0, path: "/value", expected: 1, actual: 2,
  });
});

test("non-finite observations fail before they can become JSON null", async () => {
  await assert.rejects(replay(bindings, "counter", trace(1), () => NaN), /cannot preserve/);
});

test("replay stops at the first mismatch before a later driver error", async () => {
  const result = await replay(bindings, "counter", trace(0, 1), (command) => {
    if (command === 1) throw new Error("unrelated later driver failure");
    return { value: 2 };
  });
  assert.equal(result.mismatch?.step, 0);
  assert.equal(result.mismatch?.actual, 2);
});

test("Apalache replay decodes only model-declared units and preserves ordinary UNIT records", async () => {
  const source = JSON.stringify({
    "#meta": { format: "ITF" },
    states: [{ command: { tag: "Start", value: { tag: "UNIT" } }, observation: { tag: "UNIT" } }],
  });
  await assert.rejects(replay(bindings, "todo.counterexample", source, () => null));
  const result = await replayCounterexample(wasm, "todo.counterexample", source, (command) => {
    assert.deepEqual(command, { tag: "Start", value: [] });
    return { tag: "UNIT" };
  }, ["/command/value"]);
  assert.deepEqual(result, { steps: 0, mismatch: null });
});
