import { isDeepStrictEqual } from "node:util";
import { expect, test } from "vitest";
import {
  differs, forwardCut, oracleFixedSeed, oracleProperty, oracleRouteOf, pass, readOracleRunConfig,
  scheduleFrom, useOracleClock, withOracleClock, withinTurns,
} from "../../npm/oracles.ts";
import { loadTenkei, traceVerdict } from "../../npm/node.ts";

const wasm = await loadTenkei();

oracleProperty({
  id: "clock.deadline",
  law: {
    statement: "A reservation expires at the scheduled deadline.",
    authority: "src/wasm/control.rs",
    limits: "One timer without cancellation.",
  },
  histories: [1, 50],
  model: delay => delay,
  driver: async (delay, observe) => {
    const elapsed = await withOracleClock(() => new Promise<number>(resolve => {
      setTimeout(() => resolve(Date.now()), delay);
    }));
    observe("expiry", elapsed);
  },
  check: (_, trace, expected) => differs("expiry", "clock.deadline", trace[0]?.value, expected) ?? pass,
  calibrations: [{
    name: "late expiry",
    law: "clock.deadline",
    history: { enumerated: 0 },
    corrupt: () => [{ checkpoint: "expiry", value: 2 }],
  }],
}, (name, body, timeout) => test(name, body, timeout));

test("differs compares data by value including unordered containers and error causes", () => {
  const values = [
    null, undefined, 0, -0, NaN, Infinity, -Infinity, false, true, 1, 1n, "1", "\ud800", {}, { x: undefined },
    [2, 1], [1, 2], { a: 1, b: 2 }, { b: 2, a: 1 },
    new Set([1n, 2n]), new Set([2n, 1n]),
    new Map([[1, "a"], [2, "b"]]), new Map([[2, "b"], [1, "a"]]),
    new Error("closed", { cause: -0 }), new Error("closed", { cause: 0 }),
  ];
  for (const expected of values) {
    for (const actual of values) {
      const mismatch = differs("view", "same_data", actual, expected);
      expect(mismatch === undefined).toBe(isDeepStrictEqual(actual, expected));
    }
  }
});

test("equal values still require a valid law and supported data", () => {
  for (const law of ["", " \t", "\ud800", 42 as unknown as string]) {
    expect(() => differs("view", law, 1, 1)).toThrow();
  }
  expect(differs("view", "在庫", 1, 1)).toBeUndefined();
  for (const value of [Symbol("id"), () => 1, { nested: Symbol("id") }]) {
    expect(() => differs("view", "same_data", value, value)).toThrow(/outside the oracle data domain/);
  }
});

test("forward cuts skip intermediate publications and never move backward", () => {
  const cuts = [0, 1, 2, 1, 3];
  for (let index = 0; index <= cuts.length; index++) {
    for (const value of [0, 1, 2, 3, 4]) {
      expect(forwardCut(cuts, value, index, Object.is))
        .toBe(cuts.findIndex((candidate, i) => i >= index && candidate === value));
    }
  }
});

test("a custom cut predicate short-circuits on the first match and preserves thrown values", () => {
  const cuts = [{ version: 0 }, { version: 1 }, { version: 2 }];
  expect(forwardCut(cuts, { version: 1 }, 1, (candidate, observed) => {
    expect(candidate).toBe(cuts[1]);
    return candidate.version === observed.version;
  })).toBe(1);
  const failure = new Error("comparison failed");
  expect(() => forwardCut(cuts, cuts[1], 1, () => { throw failure; })).toThrow(failure);
});

test("route declarations survive spread but cannot attest to a changed or serialized seed", () => {
  const declared = oracleFixedSeed(-3, { count: 4 });
  expect(oracleRouteOf({ ...declared })).toBe("fixed seed");
  expect(oracleRouteOf({ ...declared, seed: -1 })).toBe("random seed");
  expect(oracleRouteOf(JSON.parse(JSON.stringify(declared)))).toBe("random seed");
  expect(oracleRouteOf({ seed: 42, path: "0" })).toBe("fixed history");
});

test("replay configuration preserves path, property, unit and multiplier", () => {
  const env = {
    ORACLE_SEED: "-3", ORACLE_PROPERTY: "todo.remove_target", ORACLE_PATH: "0:2:1",
    ORACLE_UNIT: "random seed: generated", ORACLE_RUNS_MULTIPLIER: "3",
  };
  expect(readOracleRunConfig(env)).toMatchObject({
    campaignSeed: -3, replayPath: "0:2:1", replayProperty: "todo.remove_target",
    replayUnit: "random seed: generated", multiplier: 3,
  });
  for (const invalid of [{ ORACLE_PATH: "1" }, { ORACLE_RUNS_MULTIPLIER: "0" }]) {
    expect(() => readOracleRunConfig(invalid)).toThrow();
  }
});

test("queue choices preserve FIFO and reproduce cross-client release order", async () => {
  for (const [choices, order] of [
    [[], [0, 1, 2, 3, 4]],
    [[1], [1, 0, 2, 3, 4]],
    [[1, 1, 2], [1, 3, 0, 2, 4]],
    [[8, 7, 6, 5], [3, 1, 0, 4, 2]],
  ] as const) {
    const schedule = scheduleFrom(choices);
    const labels = ["a write", "b write", "a commit", "c read", "b commit"];
    const observed: number[] = [];
    const completions = labels.map((label, i) => schedule.schedule(i, label).then(index => observed.push(index)));
    await schedule.waitIdle();
    await Promise.all(completions);
    expect(schedule.released()).toEqual(order.map(i => labels[i]));
    expect(observed).toEqual(order);
  }
});

test("a queue holds rejections until release and drains continuations", async () => {
  const queue = scheduleFrom([1]);
  const failure = new Error("write rejected");
  const held = queue.schedule(Promise.reject(failure), "a write");
  const read = queue.schedule("found", "b read").then(value => queue.schedule(value, "b commit"));
  await queue.waitOne();
  expect(await withinTurns(held, 0)).toBe(false);
  await queue.waitIdle();
  await expect(read).resolves.toBe("found");
  await expect(held).rejects.toBe(failure);
  expect(queue.released()).toEqual(["b read", "a write", "b commit"]);
});

test("virtual timers restore the real clock and keep microtasks between deadlines", async () => {
  const realDate = Date;
  const history = async () => {
    const start = Date.now();
    const events: (number | string)[] = [];
    const timer = setTimeout(() => events.push("cancelled"), 2);
    clearTimeout(timer);
    setTimeout(() => {
      events.push(Date.now() - start);
      queueMicrotask(() => events.push("microtask"));
    }, 5);
    await new Promise<void>(resolve => setTimeout(resolve, 12));
    events.push(Date.now() - start);
    return events;
  };
  const clock = useOracleClock({ maxTimers: 2 });
  let expected;
  try {
    const pending = history();
    await clock.advanceBy(12);
    expected = await pending;
  } finally {
    clock.release();
  }
  expect(expected).toEqual([5, "microtask", 12]);
  expect(await withOracleClock(history, { maxTimers: 2 })).toEqual(expected);
  expect(Date).toBe(realDate);
});

test("manual time honors tied deadlines, interval cancellation, and a zero callback budget", async () => {
  const clock = useOracleClock({ now: 50 });
  try {
    const events: string[] = [];
    const interval = setInterval(() => events.push("repeat"), 2);
    setTimeout(() => { clearInterval(interval); events.push("stop"); }, 4);
    await clock.advanceBy(3);
    expect(events).toEqual(["repeat"]);
    expect(Date.now()).toBe(53);
    await clock.runAll();
    expect(events).toEqual(["repeat", "stop"]);
    expect(Date.now()).toBe(54);
  } finally {
    clock.release();
  }
  const blocked = useOracleClock({ maxTimers: 0 });
  try {
    setTimeout(() => { throw new Error("timer should not fire"); });
    await expect(blocked.runAll()).rejects.toMatchObject({ law: "bounded clock", checkpoint: "clock" });
  } finally {
    blocked.release();
  }
});

test("separate clock histories repeat handles and isolate retained date readers", async () => {
  const history = async () => {
    const clock = useOracleClock({ now: 1 });
    try {
      const read = Date.now;
      const timer = setTimeout(() => {}, 3);
      await clock.runAll();
      return { id: Number(timer), read };
    } finally {
      clock.release();
    }
  };
  const first = await history();
  const second = await history();
  expect(first.id).toBe(second.id);
  expect(first.read()).toBe(4);
});

test("trace verdicts keep the identity of missing or reordered checkpoints", () => {
  const row = { checkpoint: "0", value: { title: "first" } };
  const expected = [row.value, row.value];
  expect(traceVerdict(wasm, "steps", expected, [row, row])).toMatchObject({
    kind: "violation", law: "steps", checkpoint: "1", difference: "checkpoint",
  });
  expect(traceVerdict(wasm, "steps", expected, [row])).toMatchObject({
    kind: "violation", checkpoint: "1", difference: "observation",
  });
  expect(traceVerdict(wasm, "steps", [null], [{ ...row, value: undefined }])).toMatchObject({
    kind: "violation", checkpoint: "0", difference: "missing observation",
  });
});
