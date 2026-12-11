import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

import { TodoApp } from "../examples/todo.ts";
import { replay } from "./index.ts";
import { createMutationSwitch } from "./mutation.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

test("a Wasm mutation switch changes the Todo branch and measures infection", async () => {
  const source = readFileSync("fixtures/todo-lifecycle.itf.json", "utf8");
  const site = "todo.duplicate.skip";
  const clean = createMutationSwitch(wasm);
  const active = createMutationSwitch(wasm, site);

  try {
    const cleanApp = new TodoApp();
    const mutatedApp = new TodoApp();
    const control = await replay(wasm, "todo.unique_ids", source,
      (command) => cleanApp.dispatch(command, (present) => clean.choose(site, present, false)));
    const changed = await replay(wasm, "todo.unique_ids", source,
      (command) => mutatedApp.dispatch(command, (present) => active.choose(site, present, false)));

    assert.equal(control.mismatch, null);
    assert.deepEqual(changed.mismatch, {
      law: "todo.unique_ids", step: 3, path: "/status", expected: "duplicate", actual: "added",
    });
    assert.deepEqual(clean.count(site), { evaluations: 2, infections: 1, original_true: 1 });
    assert.deepEqual(active.count(site), clean.count(site));
  } finally {
    clean.free();
    active.free();
  }
});

test("Wasm comparison mutation counts equal operands and preserves unordered comparisons", () => {
  const active = createMutationSwitch(wasm, "boundary");
  try {
    assert.equal(active.compareNumbers("boundary", "<", 2, 2), true);
    assert.equal(active.compareNumbers("boundary", "<", NaN, 2), false);
    assert.equal(active.compareNumbers("boundary", "<", 1, 2), true);
    assert.deepEqual(active.count("boundary"), { evaluations: 3, infections: 1, original_true: 1 });
  } finally {
    active.free();
  }
});
