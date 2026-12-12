import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { setImmediate } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { TodoApp } from "../examples/todo.ts";
import { createCampaign, forwardCut } from "./campaign.ts";
import type { CampaignBindings, DriverFactory, History, Model, TraceCorruptor } from "./campaign.ts";
import type { Json, OracleBindings, Step } from "./index.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
const bindings: CampaignBindings & OracleBindings = wasm;

const law = "todo.unique_ids";
const duplicate = "duplicate.add";
const witness = { checkpoint: duplicate, path: "/status" };
const steps: Step[] = JSON.parse(bindings.parseTrace(
  readFileSync(resolve("fixtures", "todo-lifecycle.itf.json"), "utf8"),
));
const history: History = { id: "Quint Todo trace", seed: 42, commands: steps.map(({ command }) => command) };

function status(value: Step["expected"]): unknown {
  return value && typeof value === "object" && !Array.isArray(value) ? value.status : undefined;
}

const model: Model = async (commands) => {
  await setImmediate();
  if (commands.length !== history.commands.length) return null;
  const step = steps.findIndex(({ expected }) => status(expected) === "duplicate");
  return [{ step, name: duplicate, expected: { status: "duplicate" } }];
};

function todoDriver(allowDuplicate = false): DriverFactory {
  return async () => {
    await setImmediate();
    const todos = new TodoApp(allowDuplicate);
    let started = false;
    return async (command) => {
      await setImmediate();
      if (command && typeof command === "object" && !Array.isArray(command) && command.tag === "Start") {
        assert.equal(started, false, "each history needs its own Todo driver");
        started = true;
      }
      const state = status(todos.dispatch(command));
      assert.equal(typeof state, "string");
      return { value: { status: state as string }, reached: state === "duplicate" ? [duplicate] : [] };
    };
  };
}

test("Todo publishing may skip or repeat a snapshot but cannot go back", () => {
  const app = new TodoApp();
  const cuts = steps.map(({ expected }) => expected);
  const observations = history.commands.map((command) => app.dispatch(command));
  assert.equal(forwardCut(wasm, cuts, observations[0], 0), 0);
  const published = forwardCut(wasm, cuts, observations[4], 0);
  assert.equal(published, 4);
  assert.equal(forwardCut(wasm, cuts, observations[4], published), 4);
  assert.equal(forwardCut(wasm, cuts, observations[2], published), null);
  assert.equal(forwardCut(wasm, cuts, observations[4], Number.MAX_SAFE_INTEGER), null);
});

test("campaign can await fresh Todo drivers and reports coverage shortfalls", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  const report = { histories: 2, reach: { [duplicate]: 2 } };
  assert.deepEqual(await oracle.run(law, [history, history], { [duplicate]: 2 }), { ok: true, value: report });
  assert.deepEqual(await oracle.run(law, [history, history], { [duplicate]: 3 }), {
    ok: false, error: { kind: "insufficient_reach", detail: { report, missing: { [duplicate]: 1 } } },
  });
  assert.deepEqual(await oracle.verifyDeterminism(law, history), {
    ok: true, value: { violation: null, reach: { [duplicate]: 1 } },
  });
});

test("calibration reports the Quint fixture's first duplicate mismatch", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  assert.deepEqual(await oracle.calibrate(law, history, witness, todoDriver(true)), {
    ok: true,
    value: {
      checkpoint: duplicate,
      mismatch: { law, step: 3, path: "/status", expected: "duplicate", actual: "added" },
    },
  });
});

test("mutant setup and driver rejection remain execution failures", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  const setupFailure = async () => {
    await setImmediate();
    throw new Error("fixture unavailable");
  };
  assert.deepEqual(await oracle.calibrate(law, history, witness, setupFailure), {
    ok: false,
    error: {
      kind: "mutant_execution", detail: { kind: "driver_setup", detail: { message: "fixture unavailable" } },
    },
  });
  const driveFailure: DriverFactory = () => async () => {
    await setImmediate();
    throw new Error("command unavailable");
  };
  assert.deepEqual(await oracle.calibrate(law, history, witness, driveFailure), {
    ok: false,
    error: {
      kind: "mutant_execution",
      detail: { kind: "driver_step", detail: { message: "command unavailable", step: 0 } },
    },
  });
});

test("shrink awaits a new model plan for each candidate and replays both histories", async () => {
  const name = "must-retain-second-add";
  const shrinkModel: Model = async (commands) => {
    await setImmediate();
    const step = commands.indexOf("second add");
    return step >= 0 && commands.slice(0, step).includes("add")
      ? [{ step, name: "second_add", expected: { added: false } }]
      : null;
  };
  const shrinkDriver: DriverFactory = () => async (command) => {
    await setImmediate();
    if (command === "unreachable") throw new Error("the engine should stop at the failed checkpoint");
    return { value: { added: true }, reached: [] };
  };
  const oracle = createCampaign(bindings, shrinkModel, shrinkDriver);
  const history = {
    id: "fixture", seed: Number.MAX_SAFE_INTEGER, commands: ["add", "noise", "second add", "unreachable"],
  };
  const shrunk = await oracle.shrink(name, history, 30);
  assert.ok(shrunk.ok, JSON.stringify(shrunk));
  const artifact = shrunk.value;
  assert.deepEqual(artifact.witness, { checkpoint: "second_add", path: "/added" });
  assert.deepEqual(artifact.original, history);
  assert.deepEqual(artifact.reduced, { ...history, commands: ["add", "second add"] });
  for (const [which, step] of [["original", 2], ["reduced", 1]] as const) {
    assert.deepEqual(await oracle.replay(artifact, which), {
      ok: true,
      value: {
        checkpoint: "second_add",
        mismatch: { law: name, path: "/added", step, expected: false, actual: true },
      },
    });
  }
});

test("determinism compares observations before the first checkpoint", async () => {
  let version = 0;
  const oracle = createCampaign(bindings, () => [{ step: 1, name: "finish", expected: "done" }], () => {
    const instance = ++version;
    return (command) => ({ value: command === "finish" ? "done" : instance, reached: [] });
  });
  assert.deepEqual(await oracle.verifyDeterminism("stable", { id: "fixture", commands: ["start", "finish"] }), {
    ok: false,
    error: {
      kind: "observation_changed",
      detail: { step: 0, first: { value: 1, reached: [] }, second: { value: 2, reached: [] } },
    },
  });
});

test("unsafe numbers and invalid callback results cannot become law verdicts", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  await assert.rejects(oracle.evaluate(law, { ...history, seed: 2 ** 53 }), /safe JSON range/);
  await assert.rejects(wasm.runCampaignOperation(
    '{"operation":"evaluate","law":"unsafe","history":{"id":"unsafe","commands":[{"value":9007199254740993}]}}',
    () => "null", () => () => "",
  ), /safe integer range/);
  const invalidObservation = createCampaign(bindings, model, () => () => ({ value: NaN, reached: [] }));
  assert.deepEqual(await invalidObservation.evaluate(law, history), {
    ok: false, error: { kind: "driver_step", detail: { message: "Number exceeds the safe JSON range", step: 0 } },
  });
  const invalidModel: Model = () => { throw new Error("model unavailable"); };
  assert.deepEqual(await createCampaign(bindings, invalidModel, todoDriver()).evaluate(law, history), {
    ok: false, error: { kind: "model", detail: { message: "model unavailable" } },
  });
});

test("compares adjacent JSON floating point values without rounding them together", async () => {
  const expected = 1.2931664098277251;
  const actual = 1.2931664098277253;
  const mismatch = { law, step: 0, path: "", expected, actual };
  assert.deepEqual(JSON.parse(bindings.compareObservations(JSON.stringify({
    law, expected: [expected], actual: [actual],
  }))), mismatch);
  const oracle = createCampaign(bindings, () => [{ step: 0, name: "value", expected }],
    () => () => ({ value: actual, reached: [] }));
  assert.deepEqual(await oracle.evaluate(law, { id: "adjacent values", commands: [null] }), {
    ok: true, value: { reach: {}, violation: { checkpoint: "value", mismatch } },
  });
});

test("a rejected candidate model aborts shrink before driving the candidate", async () => {
  const initial = { id: "fixture", commands: ["noise", "failure"] };
  const factoryHistories: Json[][] = [];
  const oracle = createCampaign(bindings, async (commands) => {
    await setImmediate();
    if (commands.length < initial.commands.length) throw new Error("Quint model unavailable");
    return [{ step: 1, name: "failure", expected: "expected outcome" }];
  }, () => {
    const driven: Json[] = [];
    factoryHistories.push(driven);
    return (command) => {
      driven.push(command);
      return { value: "observed outcome", reached: [] };
    };
  });
  assert.deepEqual(await oracle.shrink("law", initial, 10), {
    ok: false, error: {
      kind: "execution", detail: { kind: "model", detail: { message: "Quint model unavailable" } },
    },
  });
  assert.deepEqual(factoryHistories, [initial.commands]);
});

test("synchronous plans are captured before the next microtask", async () => {
  const oracle = createCampaign(bindings, () => {
    const plan = [{ step: 0, name: "value", expected: "observed" }];
    queueMicrotask(() => { plan[0].expected = "subsequent mutation"; });
    return plan;
  }, () => () => ({ value: "observed", reached: [] }));
  assert.deepEqual(await oracle.evaluate(law, { id: "snapshot", commands: [null] }), {
    ok: true, value: { reach: {}, violation: null },
  });
});

function jsDiagnostic(kind: string, name: string | null, message: string): string {
  return JSON.stringify([kind, name, message]);
}

test("detailed shrinking preserves the first mismatch and reports the final rejected failure", async () => {
  const history = { id: "faulty workflow", seed: 12, commands: ["start", "arm", "noise", "fail"] };
  const model: Model = async (commands) => {
    await setImmediate();
    const step = commands.indexOf("fail");
    return step < 0 ? null : [{ step, name: "completion", expected: "done" }];
  };
  const oracle = createCampaign(bindings, model, () => {
    let started = false;
    let armed = false;
    return async (command) => {
      if (command === "start") started = true;
      if (command === "arm") armed = true;
      if (command === "fail" && !started) throw new Error("missing start");
      if (command === "fail" && !armed) throw new Error("missing arm");
      return { value: "wrong", reached: [] };
    };
  });

  const result = await oracle.shrinkFailure(law, history, 40);
  assert.ok(result.ok, JSON.stringify(result));
  const { artifact, original_failure, reduced_failure, non_reproducing } = result.value;
  assert.deepEqual(artifact.original, history);
  assert.deepEqual(artifact.reduced, { ...history, commands: ["start", "arm", "fail"] });
  assert.deepEqual(artifact.fingerprint, {
    kind: "comparison", detail: { law, witness: { checkpoint: "completion", path: "" } },
  });
  assert.deepEqual(non_reproducing.at(-1), {
    history: { ...history, commands: ["arm", "fail"] },
    failure: { kind: "driver_step", detail: { step: 1, message: jsDiagnostic("object", "Error", "missing start") } },
  });
  const roundTrip = JSON.parse(JSON.stringify(artifact));
  assert.deepEqual(await oracle.replayFailure(roundTrip, "original"), { ok: true, value: original_failure });
  assert.deepEqual(await oracle.replayFailure(roundTrip), { ok: true, value: reduced_failure });
});

test("detailed shrinking preserves a driver error and treats model failure as infrastructure", async () => {
  const history = { id: "write crashes", seed: null, commands: ["noise", "write"] };
  const model: Model = (commands) => {
    const step = commands.indexOf("write");
    return step < 0 ? null : [{ step, name: "write", expected: "saved" }];
  };
  const factory: DriverFactory = () => (command) => {
    if (command === "write") throw new Error("connection lost");
    return { value: null, reached: [] };
  };
  const oracle = createCampaign(bindings, model, factory);
  const result = await oracle.shrinkFailure(law, history, 10);
  assert.ok(result.ok, JSON.stringify(result));
  const { artifact, original_failure, reduced_failure } = result.value;
  assert.deepEqual(artifact.reduced.commands, ["write"]);
  assert.deepEqual(artifact.fingerprint, { kind: "driver_step", detail: { message: jsDiagnostic("object", "Error", "connection lost") } });
  assert.deepEqual(original_failure, { kind: "driver_step", detail: { message: jsDiagnostic("object", "Error", "connection lost"), step: 1 } });
  assert.deepEqual(reduced_failure, { kind: "driver_step", detail: { message: jsDiagnostic("object", "Error", "connection lost"), step: 0 } });
  const failingSetup = createCampaign(bindings, model, () => { throw new Error("connection lost"); });
  assert.deepEqual(await failingSetup.replayFailure(artifact), {
    ok: false, error: { kind: "wrong_failure", detail: {
      kind: "driver_setup", detail: { message: jsDiagnostic("object", "Error", "connection lost") },
    } },
  });
  const faultyModel = createCampaign(bindings, (commands) => {
    if (commands.length === 1) throw new Error("Quint unavailable");
    return model(commands);
  }, factory);
  assert.deepEqual(await faultyModel.shrinkFailure(law, history, 10), {
    ok: false, error: { kind: "execution", detail: { kind: "model", detail: { message: "Quint unavailable" } } },
  });
});

test("detailed replay distinguishes error names and uses the first nested aggregate failure", async () => {
  const history = { id: "broken write", seed: null, commands: ["write"] };
  const model: Model = () => [{ step: 0, name: "write", expected: "saved" }];
  const throws = (cause: unknown) => createCampaign(bindings, model, () => () => { throw cause; });
  const failure = new TypeError("broken write");
  const original = throws(new AggregateError([
    new AggregateError([failure, new Error("initial cleanup")], "nested wrapper"),
    new Error("outer cleanup"),
  ], "outer wrapper"));
  const result = await original.shrinkFailure(law, history, 0);
  assert.ok(result.ok, JSON.stringify(result));
  const { artifact, original_failure } = result.value;
  assert.deepEqual(artifact.fingerprint, {
    kind: "driver_step", detail: { message: jsDiagnostic("object", "TypeError", "broken write") },
  });
  assert.deepEqual(await throws(new AggregateError([failure, "different cleanup"])).replayFailure(artifact), {
    ok: true, value: original_failure,
  });

  for (const [cause, diagnostic] of [
    [new RangeError("broken write"), jsDiagnostic("object", "RangeError", "broken write")],
    ["broken write", jsDiagnostic("string", null, "broken write")],
  ]) {
    assert.deepEqual(await throws(cause).replayFailure(artifact), {
      ok: false, error: { kind: "wrong_failure", detail: {
        kind: "driver_step", detail: { step: 0, message: diagnostic },
      } },
    });
  }

  const cycle = new AggregateError([], "self");
  cycle.errors.push(cycle);
  assert.deepEqual(await throws(cycle).replayFailure(artifact), {
    ok: false, error: { kind: "wrong_failure", detail: {
      kind: "driver_step", detail: { step: 0, message: jsDiagnostic("object", "AggregateError", "self") },
    } },
  });
  assert.deepEqual(await throws(failure).evaluate(law, history), {
    ok: false, error: { kind: "driver_step", detail: { step: 0, message: "broken write" } },
  });
});

test("trace calibration corrupts a clean Quint history without restarting the Wasm driver", async () => {
  let setups = 0;
  const oracle = createCampaign(bindings, model, () => {
    setups += 1;
    return todoDriver()();
  });
  const result = await oracle.calibrateTrace(law, history, witness, (trace, [checkpoint]) => {
    assert.equal(trace.length, history.commands.length);
    assert.equal(checkpoint.name, duplicate);
    assert.deepEqual(trace[checkpoint.step], { status: "duplicate" });
    return trace.map((value, step) => step === checkpoint.step ? { status: "added" } : value);
  });
  assert.equal(setups, 1);
  assert.deepEqual(result, {
    ok: true, value: {
      reach: { [duplicate]: 1 },
      violation: {
        checkpoint: duplicate,
        mismatch: { law, step: 3, path: "/status", expected: "duplicate", actual: "added" },
      },
    },
  });
});

test("trace calibration refuses unchanged or malformed traces and the wrong witness", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, (trace) => trace), {
    ok: false, error: { kind: "mutant_passed" },
  });
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, () => undefined), {
    ok: false, error: { kind: "corruption_not_applied" },
  });
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, () => []), {
    ok: false, error: { kind: "invalid_trace_length", detail: { expected: history.commands.length, actual: 0 } },
  });
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, () => {
    throw new Error("fixture corruption failed");
  }), {
    ok: false, error: { kind: "corruption", detail: { message: "fixture corruption failed" } },
  });
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, (trace, [checkpoint]) =>
    trace.map((value, step) => step === checkpoint.step ? { status: "duplicate", unexpected: true } : value)
  ), {
    ok: false, error: {
      kind: "wrong_witness",
      detail: {
        checkpoint: duplicate,
        mismatch: { law, step: 3, path: "/unexpected", actual: true },
      },
    },
  });
});

test("an accidental async trace corruption returns a calibration diagnostic", async () => {
  const oracle = createCampaign(bindings, model, todoDriver());
  const accidental = (async () => { throw new Error("late rejection"); }) as unknown as TraceCorruptor;
  assert.deepEqual(await oracle.calibrateTrace(law, history, witness, accidental), {
    ok: false, error: {
      kind: "corruption", detail: { message: "Trace corruption must return an array or undefined" },
    },
  });
});

test("trace calibration records synchronous observations before queued changes", async () => {
  const oracle = createCampaign(
    bindings,
    () => [{ step: 0, name: "present", expected: { state: "saved" } }],
    () => () => {
      const value = { state: "saved" };
      queueMicrotask(() => { value.state = "removed"; });
      return { value, reached: ["found"] };
    },
  );
  const result = await oracle.calibrateTrace(
    "todo.read", { id: "read", commands: ["read"] }, { checkpoint: "present", path: "/state" },
    (trace) => {
      assert.deepEqual(trace, [{ state: "saved" }]);
      return [{ state: "missing" }];
    },
  );
  assert.deepEqual(result, {
    ok: true, value: {
      reach: { found: 1 },
      violation: {
        checkpoint: "present",
        mismatch: { law: "todo.read", step: 0, path: "/state", expected: "saved", actual: "missing" },
      },
    },
  });
});
