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
import {
  RuntimeCallCut,
  calibrateRuntimeCallBudgets,
  matchRuntimeCallCut,
  planMutationReplays,
  mutationEffectDifference,
  classifyRuntimeEvidence,
  createAggregateWork,
  createMutationSwitch,
  createTestCallMeter,
  runtimeRouteWork,
  validateRuntimeCallCut,
} from "./mutation.ts";
import type { RuntimeEvidence } from "./mutation.ts";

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

test("Wasm blocks the first over-budget comparison and preserves its exact route receipt", () => {
  const site = "todo.scan.stop";
  const key: ObservationRoute = {
    law: "todo.scan_terminates",
    test: "runtime-call-budget",
    route: { kind: "fixed_history", id: "todo-lifecycle" },
  };
  const observation = encodeObservationEvidence(wasm, key, [{ status: "duplicate" }]);
  const cleanCapture = (optIn: boolean) => {
    const runtime = createMutationSwitch(wasm);
    try {
      if (optIn) runtime.enableCallBudget(key);
      assert.equal(runtime.choose(site, true, false), true);
      return [JSON.parse(runtime.evidence(observation))];
    } finally {
      runtime.free();
    }
  };
  const first = cleanCapture(true);
  const repeat = cleanCapture(true);
  assert.equal(first[0].bounded_calls, true);
  const budgets = calibrateRuntimeCallBudgets(wasm, site, first, repeat);
  const [budget] = budgets;
  assert.deepEqual(budgets, [{ key, active_site: site, limit: 100_000 }]);
  assert.deepEqual(calibrateRuntimeCallBudgets(wasm, site, first, cleanCapture(false)), []);

  const stableLongRun = structuredClone(first);
  stableLongRun[0].sites[site].evaluations = 1001;
  assert.equal(calibrateRuntimeCallBudgets(wasm, site, stableLongRun, stableLongRun)[0].limit, 100_100);
  const unstable = calibrateRuntimeCallBudgets(wasm, site, first, stableLongRun);
  assert.deepEqual(unstable, [{ key, active_site: site, limit: 100_100, baseline: "unstable" }]);
  const clocked = calibrateRuntimeCallBudgets(wasm, site, first, [{ ...repeat[0], clocked: true }]);
  assert.deepEqual(clocked, [{ key, active_site: site, limit: 100_000, baseline: "clocked" }]);
  stableLongRun[0].sites[site].evaluations = 100_000_000_000_000;
  assert.throws(() => calibrateRuntimeCallBudgets(wasm, site, stableLongRun, stableLongRun), /safe integers/);

  const active = createMutationSwitch(wasm, site);
  try {
    assert.throws(() => active.enableCallBudget(key, { ...budget, limit: Number.MAX_SAFE_INTEGER }), /safe integers/);
    assert.throws(() => active.enableCallBudget(key, { ...budget, active_site: "different" }), /match/);
    active.enableCallBudget(key, clocked[0]);
    assert.equal(active.choose(site, true, false), false);
    for (let index = 1; index < budget.limit; index++) active.choose("visit", false, false);

    const expected = { ...budget, evaluations: budget.limit + 1, selected_infections: 1 };
    const checkCut = (error: unknown) => {
      assert.ok(error instanceof RuntimeCallCut);
      assert.deepEqual(error.receipt, expected);
      assert.equal(validateRuntimeCallCut(wasm, error.receipt, budgets), true);
      assert.equal(validateRuntimeCallCut(wasm, error.receipt, budgets, true), false);
      assert.equal(validateRuntimeCallCut(wasm, error.receipt, clocked), false);
      assert.equal(matchRuntimeCallCut(wasm, error.receipt, clocked), true);
      assert.equal(matchRuntimeCallCut(wasm, error.receipt, unstable), false);
      return true;
    };
    assert.throws(() => active.compareNumbers(site, "==", 4, 4), checkCut);
    assert.throws(() => active.choose("another", true, false), checkCut);
    assert.throws(() => active.evidence(observation), checkCut);
    assert.deepEqual(active.count(site), { evaluations: 1, infections: 1, original_true: 1 });
    assert.equal(active.count("another"), null);
    const uninfected = { ...expected, selected_infections: 0 };
    assert.equal(validateRuntimeCallCut(wasm, uninfected, budgets), false);
    assert.equal(matchRuntimeCallCut(wasm, uninfected, budgets), true);
    assert.equal(matchRuntimeCallCut(wasm, expected, [{ ...budget, key: { ...key, test: "other" } }]), false);
    assert.throws(() => validateRuntimeCallCut(wasm, { ...expected, evaluations: Number.MAX_SAFE_INTEGER + 1 }, budgets),
      /safe integers/);
  } finally {
    active.free();
  }
});

test("Wasm shares one test budget across switches with independent route counts", () => {
  const budget = { law: "todo.scan_terminates", test: "runtime-shared-budget", active_site: "scan", limit: 3 };
  const first: ObservationRoute = {
    law: budget.law, test: budget.test, route: { kind: "fixed_history", id: "first" },
  };
  const next: ObservationRoute = { ...first, route: { kind: "fixed_history", id: "next" } };
  const other: ObservationRoute = { ...next, test: "different" };
  assert.throws(() => createTestCallMeter(wasm, { ...budget, limit: Number.MAX_SAFE_INTEGER }), /safe integers/);
  const meter = createTestCallMeter(wasm, budget);
  const independent = createTestCallMeter(wasm, budget);
  const firstSwitch = createMutationSwitch(wasm, budget.active_site);
  const nextSwitch = createMutationSwitch(wasm, budget.active_site);
  const otherSwitch = createMutationSwitch(wasm, budget.active_site);
  try {
    assert.throws(() => nextSwitch.enableTestCallBudget(other, meter), /test|owner|match/);
    firstSwitch.enableTestCallBudget(first, meter);
    nextSwitch.enableTestCallBudget(next, meter);
    otherSwitch.enableTestCallBudget(next, independent);
    assert.equal(firstSwitch.choose(budget.active_site, true, false), false);
    assert.equal(firstSwitch.choose("visit", true, true), true);
    assert.equal(nextSwitch.choose("visit", true, true), true);
    assert.equal(otherSwitch.choose("visit", true, true), true);

    const expected = { key: next, active_site: budget.active_site, limit: 3, evaluations: 4, selected_infections: 1 };
    const checkCut = (error: unknown) => {
      assert.ok(error instanceof RuntimeCallCut);
      assert.deepEqual(error.receipt, expected);
      assert.equal(matchRuntimeCallCut(wasm, error.receipt, budget), true);
      assert.equal(validateRuntimeCallCut(wasm, error.receipt, budget), true);
      assert.equal(validateRuntimeCallCut(wasm, error.receipt, budget, true), false);
      assert.equal(matchRuntimeCallCut(wasm, error.receipt, { ...budget, test: "different" }), false);
      return true;
    };
    assert.throws(() => nextSwitch.choose("visit", true, true), checkCut);
    assert.throws(() => firstSwitch.choose("visit", true, true), checkCut);
    assert.equal(firstSwitch.count("visit")?.evaluations, 1);
    assert.equal(nextSwitch.count("visit")?.evaluations, 1);
    assert.equal(nextSwitch.count(budget.active_site), null);
    assert.equal(otherSwitch.choose("visit", true, true), true);
  } finally {
    firstSwitch.free();
    nextSwitch.free();
    otherSwitch.free();
    meter.free();
    independent.free();
  }
});

test("Wasm charges aggregate work from exact, stable opted-in routes", () => {
  const site = "todo.scan.stop";
  const key: ObservationRoute = {
    law: "todo.scan_terminates",
    test: "runtime-aggregate-work",
    route: { kind: "fixed_history", id: "todo-lifecycle" },
  };
  const capture = (active: string | undefined, optedIn: boolean): RuntimeEvidence[] => {
    const runtime = createMutationSwitch(wasm, active);
    try {
      if (optedIn) runtime.enableCallBudget(key);
      runtime.choose(site, true, false);
      runtime.choose("visit", false, false);
      const observation = encodeObservationEvidence(wasm, key, [{ status: "duplicate" }]);
      return [JSON.parse(runtime.evidence(observation))];
    } finally {
      runtime.free();
    }
  };
  const first = capture(undefined, true);
  const repeat = capture(undefined, true);
  const active = capture(site, true);
  assert.deepEqual(runtimeRouteWork(wasm, site, first, repeat, active), [{ key, calls: 2n }]);
  assert.deepEqual(runtimeRouteWork(wasm, site, first, capture(undefined, false), active), []);
  assert.deepEqual(runtimeRouteWork(wasm, "other", first, repeat, active), []);
  assert.deepEqual(runtimeRouteWork(wasm, site, first, repeat, capture(site, false)), []);
  const unstable = structuredClone(repeat);
  unstable[0].sites.visit.evaluations++;
  assert.deepEqual(runtimeRouteWork(wasm, site, first, unstable, active), []);

  active[0].sites.visit.evaluations = Number.MAX_SAFE_INTEGER;
  assert.deepEqual(runtimeRouteWork(wasm, site, first, repeat, active), [{ key, calls: 9_007_199_254_740_992n }]);
  active[0].sites.visit.evaluations++;
  assert.throws(() => runtimeRouteWork(wasm, site, first, repeat, active), /safe integers/);
});

test("Wasm aggregate work crosses strictly and retains the first crossing in bigint", () => {
  const work = createAggregateWork(wasm, [4n, 1n]);
  try {
    assert.equal(work.limit, 100_000n);
    assert.equal(work.counted, 0n);
    assert.equal(work.charge(50_000n), false);
    assert.equal(work.charge(50_000n), false);
    assert.equal(work.counted, 100_000n);
    assert.equal(work.charge(1n), true);
    assert.equal(work.charge(10n), false);
    assert.equal(work.counted, 100_001n);
    assert.throws(() => work.charge(-1n), /unsigned 128-bit/);
  } finally {
    work.free();
  }

  const wide = createAggregateWork(wasm, [1n << 100n]);
  try {
    assert.equal(wide.limit, 10n << 100n);
    assert.equal(wide.charge(wide.limit - 1n), false);
    assert.equal(wide.charge(2n), true);
    assert.equal(wide.counted, (10n << 100n) + 1n);
  } finally {
    wide.free();
  }
});

test("replay plans preserve missed, asymmetric and shared detections separately", () => {
  const targets = [1, 2, 3, 4];
  const first = { site: 1, detectedBy: ["a", "b"] };
  const empty = { site: 2, detectedBy: [] };
  const histories = [
    { id: "first", outcomes: [first, empty] },
    { id: "redundant", outcomes: [empty] },
    { id: "later", outcomes: [{ site: 1, detectedBy: ["a"] }] },
  ];
  const plan = planMutationReplays(wasm, { targets, histories });
  assert.deepEqual(plan, { selected: [{ id: "first", sites: [1, 2] }, { id: "later", sites: [1] }], unreached: [3, 4] });
  assert.deepEqual(planMutationReplays(wasm, {
    targets, histories: histories.filter(h => plan.selected.some(r => r.id === h.id)),
  }), plan);
  for (const invalid of [
    { targets: [1, 1], histories: [] },
    { targets: [1], histories },
    { targets, histories: [...histories, histories[0]] },
    { targets, histories: [{ id: "x", outcomes: [first, first] }] },
    { targets, histories: [{ id: "x", outcomes: [{ site: 1, detectedBy: [" "] }] }] },
    ...[0, -1, 1.5, 2 ** 32].map(site => ({ targets: [site], histories: [] })),
  ]) assert.throws(() => planMutationReplays(wasm, invalid));
});

test("replay observations retain distinct failure modes without splitting reordered labels", () => {
  const row = (id: string, observations: Record<string, string>) => ({
    id, outcomes: [{ site: 1, detectedBy: ["x", "y"], observations }],
  });
  const plan = planMutationReplays(wasm, {
    targets: [1],
    histories: [
      row("a", { x: "effects", y: "value" }),
      row("b", { y: "value", x: "effects" }),
      row("c", { x: "throws:TypeError", y: "value" }),
    ],
  });
  assert.deepEqual(plan.selected, [{ id: "a", sites: [1] }, { id: "c", sites: [1] }]);
  assert.throws(() => planMutationReplays(wasm, { targets: [1], histories: [row("bad", { x: " " })] }));
});

test("effect differences distinguish order, missing callbacks and extra calls", () => {
  const expected = ["a", "b", "a"];
  assert.equal(mutationEffectDifference(wasm, expected, expected), null);
  assert.deepEqual(mutationEffectDifference(wasm, expected, ["a", "a", "b"]), { first: 1, missing: 0, extra: 0 });
  assert.deepEqual(mutationEffectDifference(wasm, expected, ["a", "b"]), { first: 2, missing: 1, extra: 0 });
  assert.deepEqual(mutationEffectDifference(wasm, expected, ["a", "a", "a"]), { first: 1, missing: 1, extra: 1 });
  assert.deepEqual(mutationEffectDifference(wasm, [], ["a"]), { first: 0, missing: 0, extra: 1 });
});
