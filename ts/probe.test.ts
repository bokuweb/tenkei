import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import test from "node:test";
import { TodoApp } from "../examples/todo.ts";
import { createProbes, checkWorkBound } from "./probe.ts";
import type { ProbeBindings, ProbeControl } from "./probe.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
const bindings: ProbeBindings = wasm;

const duplicate = "todo#duplicate";

function recordAdditions(duplicateId: number, control?: ProbeControl) {
  const app = new TodoApp();
  const probes = createProbes(bindings, control);
  for (const id of [1, duplicateId]) {
    const observed = app.dispatch({ tag: "Add", value: { id, title: "fixture" } });
    assert.ok(observed && typeof observed === "object" && !Array.isArray(observed));
    probes.record(duplicate, observed.status === "duplicate");
  }
  return probes;
}

test("the Wasm probe recorder calibrates omission and both forced entries against observed Todo reach", () => {
  const reached = recordAdditions(1);
  const omitted = recordAdditions(1, { kind: "omit", detail: duplicate });
  const forcedOut = recordAdditions(1, { kind: "force", detail: { name: duplicate, entered: false } });
  const forcedIn = recordAdditions(2, { kind: "force", detail: { name: duplicate, entered: true } });
  try {
    assert.deepEqual(reached.count(duplicate), { evaluations: 2, entries: 1 });
    assert.equal(reached.compare({ [duplicate]: true }), null);
    assert.equal(omitted.count(duplicate), null);
    assert.deepEqual(omitted.compare({ [duplicate]: true }), {
      kind: "missing", detail: { name: duplicate, expected: true },
    });
    assert.deepEqual(forcedOut.compare({ [duplicate]: true }), {
      kind: "wrong_entry", detail: { name: duplicate, expected: true, observed: false },
    });
    assert.deepEqual(forcedIn.compare({ [duplicate]: false }), {
      kind: "wrong_entry", detail: { name: duplicate, expected: false, observed: true },
    });
  } finally {
    for (const recorder of [reached, omitted, forcedOut, forcedIn]) recorder.free();
  }
});

test("Wasm work limits compare counts exactly at the configured ratio", () => {
  const probes = recordAdditions(1);
  try {
    const baseline = probes.count(duplicate)?.evaluations;
    assert.equal(baseline, 2);
    assert.equal(checkWorkBound(bindings, 150, baseline, 3), null);
    assert.deepEqual(checkWorkBound(bindings, 150, baseline, 4), {
      ratio_hundredths: 150, baseline: 2, observed: 4,
    });
    assert.equal(checkWorkBound(bindings, 100, Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER), null);
    assert.deepEqual(checkWorkBound(bindings, 100, 0, 1), {
      ratio_hundredths: 100, baseline: 0, observed: 1,
    });
    assert.throws(() => checkWorkBound(bindings, 99, baseline, 3), RangeError);
    assert.throws(() => checkWorkBound(bindings, 100, baseline, Number.MAX_SAFE_INTEGER + 1), RangeError);
  } finally {
    probes.free();
  }
});
