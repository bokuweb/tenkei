import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

import { TodoApp } from "../examples/todo.ts";
import { replay } from "./index.ts";
import type { Step } from "./index.ts";
import { encodeObservationEvidence } from "./observation.ts";
import type { ObservationRoute } from "./observation.ts";
import { classifyRuntimeEvidence, createMutationSwitch } from "./mutation.ts";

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

test("Wasm classifies complete independent Todo captures and distinguishes missing evidence", () => {
  const site = "todo.duplicate.skip";
  const key: ObservationRoute = {
    law: "todo.unique_ids",
    test: "todo-runtime",
    route: { kind: "fixed_history", id: "todo-lifecycle" },
  };
  const source = readFileSync("fixtures/todo-lifecycle.itf.json", "utf8");
  const steps: Step[] = JSON.parse(wasm.parseTrace(source));
  const capture = (active?: string) => {
    const runtime = createMutationSwitch(wasm, active);
    try {
      runtime.declare(site);
      const app = new TodoApp();
      const observations = steps.map(({ command }) =>
        app.dispatch(command, (present) => runtime.choose(site, present, false)));
      return [JSON.parse(runtime.evidence(encodeObservationEvidence(wasm, key, observations)))];
    } finally {
      runtime.free();
    }
  };

  const first = capture();
  const repeat = capture();
  assert.deepEqual(classifyRuntimeEvidence(wasm, site, first, repeat, capture(site)), {
    classification: "not_judged",
    routes: [{ key, classification: "not_judged" }],
  });
  assert.equal(classifyRuntimeEvidence(wasm, site, first, repeat, []).classification, "indeterminate");
  assert.throws(() => classifyRuntimeEvidence(wasm, site, [...first, ...first], repeat, []), /duplicate/i);
});

test("Wasm classifies extra work and detects exact ratio violations without changed observations", () => {
  const site = "todo.shortcut";
  const key: ObservationRoute = {
    law: "todo.duplicate_work",
    test: "runtime-work",
    route: { kind: "fixed_history", id: "todo-lifecycle" },
  };
  const observation = encodeObservationEvidence(wasm, key, [{ status: "duplicate" }]);
  const capture = (active: string | undefined, work: number) => {
    const runtime = createMutationSwitch(wasm, active);
    try {
      runtime.choose(site, false, true);
      for (let index = 1; index < work; index++) runtime.choose("visit", false, false);
      return [JSON.parse(runtime.evidence(observation, { ratio_hundredths: 116 }))];
    } finally {
      runtime.free();
    }
  };
  const first = capture(undefined, 25);
  const repeat = capture(undefined, 25);
  for (const [observed, exceeded] of [[29, false], [30, true]] as const) {
    assert.deepEqual(classifyRuntimeEvidence(wasm, site, first, repeat, capture(site, observed)), {
      classification: "extra_work",
      routes: [{
        key,
        classification: "extra_work",
        work: { baseline: 25, observed, ratio_hundredths: 116, exceeded },
      }],
    });
  }

  const unsafeCounter = capture(site, 30);
  unsafeCounter[0].sites.visit.evaluations = Number.MAX_SAFE_INTEGER + 1;
  assert.throws(() => classifyRuntimeEvidence(wasm, site, first, repeat, unsafeCounter), /counts/);

  const highBaseline = capture(undefined, 25);
  const highActive = capture(site, 30);
  highBaseline[0].sites.visit.evaluations = Number.MAX_SAFE_INTEGER - 1;
  highActive[0].sites.visit.evaluations = Number.MAX_SAFE_INTEGER;
  assert.throws(() => classifyRuntimeEvidence(wasm, site, highBaseline, highBaseline, highActive), /totals/);
});
