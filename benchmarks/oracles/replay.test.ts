import assert from "node:assert/strict";
import test from "node:test";
import fc from "fast-check";
import { fastCheckCampaign, fastCheckReplay, oracleProperty, OracleViolation, setOracleTest, pass, differs } from "../../npm/oracles.ts";

test("Tenkei replays a fast-check counterexample at its original seed and shrink path", async () => {
  const orders = fc.array(fc.integer({ min: 0, max: 50 }), { maxLength: 8 });
  const total = (xs: readonly number[]) => xs.reduce((a, b) => a + b, 0);
  const failure = await fc.check(fc.asyncProperty(orders, async xs => total(xs) < 85), { seed: 1, numRuns: 100 });
  assert.deepEqual(failure.counterexample, [[35, 50]]);
  assert.equal(failure.counterexamplePath, "1:1:3");
  const id = "order.limit";
  Object.assign(process.env, {
    ORACLE_SEED: String(failure.seed),
    ORACLE_PATH: failure.counterexamplePath,
    ORACLE_UNIT: "random seed: generated",
    ORACLE_PROPERTY: id,
  });
  const cases: (() => Promise<void>)[] = [];
  setOracleTest((_, body) => cases.push(body));
  const seen: number[][] = [];
  oracleProperty({
    id,
    law: { statement: "The total stays below 85", authority: "Order limit", limits: "Eight orders" },
    histories: { runs: 100, arbitrary: fastCheckReplay(params => fc.sample(orders, params)) },
    model: () => true,
    driver: (xs, observe) => {
      seen.push([...xs]);
      observe("limit", total(xs) < 85);
    },
    check: (_, trace, expected) => differs("limit", id, trace[0].value, expected) ?? pass,
  });
  assert.equal(cases.length, 1);
  await assert.rejects(cases[0], OracleViolation);
  assert.deepEqual(seen, failure.counterexample);
});

test("a missing shrink candidate or unsupported unit cannot pass as a replay", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const arbitrary = fastCheckReplay(params => fc.sample(fc.constant(0), params));
  const source = { runs: 1, arbitrary };
  const selection = { kind: "replay", seed: 1, path: "0:0", property: "order.limit", unit: "random seed: generated" } as const;
  assert.throws(() => [...examples(source, selection, 1)], /select one fast-check history/);
  assert.throws(() => [...examples(source, { ...selection, unit: "random seed: insert" }, 1)], /requires a replay/);
  assert.throws(() => [...examples(source, { kind: "broad", seed: 1 }, 1)], /requires a replay/);
});

test("fixed and random batches use their own fast-check seed in order", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const values = fc.array(fc.integer(), { maxLength: 6 });
  const arbitrary = fastCheckCampaign(params => fc.sample(values, params));
  const selection = { kind: "broad", seed: 42 } as const;
  const plan = { runs: 5, fixedSeeds: [7], arbitrary };
  const histories = [...examples(plan, selection, 42)];
  assert.deepEqual(histories.map(t => t.history),
    [7, 42].flatMap(seed => fc.sample(values, { seed, numRuns: 5 })));
  const incomplete = fastCheckCampaign(() => []);
  assert.throws(() => [...examples({ ...plan, arbitrary: incomplete }, selection, 42)], /Incomplete/);
  const constructed = [{ name: "wrapped", enters: [], build: (value: number[]) => value }];
  assert.throws(() => [...examples({ ...plan, constructed }, selection, 42)], /constructed/);
});

test("constructed examples use the fixed seed, then the campaign seed for drawn bases", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const values = fc.array(fc.integer({ min: 0, max: 50 }), { maxLength: 8 });
  const arbitrary = fastCheckCampaign(params => fc.sample(values, params), values);
  const build = (base: number[]) => [...base.slice(0, 6), 40, 50];
  const source = {
    runs: 1, fixedSeeds: [7], bases: 2, drawnBases: 1, arbitrary,
    constructed: [{ name: "pair", enters: ["added"], build }],
  };
  const fixed = fc.sample(values, { seed: 7, numRuns: 2 });
  const random = fc.sample(values, { seed: 42, numRuns: 3 });
  const cases = [...examples(source, { kind: "broad", seed: 42 }, 42)];
  assert.deepEqual(cases.map(t => t.history), [
    ...fixed.map(build), build(random[2]), fixed[0], ...random.map(build), random[0],
  ]);
  assert.deepEqual(cases.slice(0, 3).map(t => [t.seed, t.path]), [[7, "0"], [7, "1"], [42, "2"]]);
  const failure = fc.check(fc.property(values, xs => xs.reduce((a, b) => a + b, 0) < 85),
    { seed: 42, examples: [[[]], [[]], [build(random[2])]], numRuns: 3 });
  const selection = { kind: "replay", seed: 42, property: "sum", unit: "random seed: pair", path: failure.counterexamplePath! } as const;
  assert.match(selection.path, /^2:.*:/);
  assert.deepEqual([...examples(source, selection, 42)].map(t => t.history), failure.counterexample);
  assert.throws(() => [...examples(source, { ...selection, path: "2:9999" }, 42)], /absent/);
  const invalid = [{ name: "bad", enters: [], build: () => [51] }];
  assert.throws(() => [...examples({ ...source, constructed: invalid }, { kind: "broad", seed: 42 }, 42)], /Cannot shrink/);
});

test("sibling shrink paths keep fast-check order across multiple batches", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const values = fc.integer({ min: 0, max: 1_000_000 });
  const seed = 42;
  const pages: string[] = [];
  const arbitrary = fastCheckCampaign(params => {
    if (params.path) pages.push(params.path);
    return fc.sample(values, params);
  });
  const [root] = examples({ runs: 1, arbitrary }, { kind: "broad", seed }, seed);
  const siblings = [...root.candidates!()];
  const expected = fc.sample(values, { seed, path: "0:0", numRuns: 100 });
  assert.equal(expected.length, 20);
  assert.deepEqual(pages, ["0:0", "0:8", "0:16"]);
  assert.deepEqual(siblings.map(t => [t.path, t.history]), expected.map((value, i) => ["0:" + i, value]));
  const last = siblings.at(-1)!;
  assert.deepEqual([...last.candidates!()].map(t => t.history),
    fc.sample(values, { seed, path: last.path + ":0", numRuns: 100 }));
});

test("qs replay visits only the requested siblings and stops at their parent's end", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const keys = fc.array(fc.constantFrom("unused", null, true, 0, false), { maxLength: 8 });
  const source = { runs: 32, arbitrary: fastCheckCampaign(params => fc.sample(keys, params)) };
  const selection = { kind: "replay", seed: 1, property: "old.filter", unit: "random seed: generated", path: "3:1:3" } as const;
  const replay = (siblings?: number) => [...examples(source, selection, 1, siblings)].map(t => [t.path, t.history]);
  assert.deepEqual(replay(), [["3:1:3", [false]]]);
  assert.deepEqual(replay(1), [["3:1:3", [false]], ["3:1:4", [false, "unused", 0]]]);
  const all = fc.sample(keys, { seed: 1, path: selection.path, numRuns: 32 });
  assert.deepEqual(replay(31), all.map((history, i) => ["3:1:" + (3 + i), history]));
  assert.throws(() => [...examples(source, { ...selection, path: "3:1:99" }, 1, 1)], /Incomplete/);
  assert.throws(() => [...examples(source, { ...selection, path: "3" }, 1, 1)], /siblings/);
  assert.throws(() => [...examples(source, { ...selection, unit: "random seed: pair" }, 1, 1)], /siblings/);
  assert.throws(() => [...examples(source, { kind: "broad", seed: 1 }, 1, 1)], /siblings/);
  assert.throws(() => [...examples({ enumerated: [1] }, selection, 1, 1)], /siblings/);
  const replayOnly = fastCheckReplay(params => fc.sample(keys, params));
  assert.throws(() => [...examples({ runs: 32, arbitrary: replayOnly }, selection, 1, 1)], /siblings/);
});

test("additional pages are lazy and keep the final shrink index across page boundaries", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const values = fc.integer({ min: 0, max: 1_000_000 });
  const selection = { kind: "replay", seed: 42, property: "limit", unit: "random seed: generated", path: "0:2" } as const;
  const pages: number[] = [];
  const arbitrary = fastCheckCampaign(params => {
    pages.push(params.numRuns);
    return fc.sample(values, params);
  });
  const replay = examples({ runs: 1, arbitrary }, selection, 42, 12);
  const first = replay.next().value!;
  assert.equal(first.path, "0:2");
  assert.deepEqual(pages, [1]);
  const expected = fc.sample(values, { seed: 42, path: "0:3", numRuns: 12 });
  assert.deepEqual([...replay].map(t => [t.path, t.history]), expected.map((value, i) => ["0:" + (3 + i), value]));
  assert.deepEqual(pages, [1, 8, 4]);
});

test("a bounded replay reports only a confirmed unread sibling after successful iteration", async () => {
  const { examples } = await import("../../npm/law-histories.ts");
  const keys = fc.array(fc.constantFrom("unused", null, true, 0, false), { maxLength: 8 });
  const calls: [string | undefined, number][] = [];
  const arbitrary = fastCheckCampaign(params => {
    calls.push([params.path, params.numRuns]);
    return fc.sample(keys, params);
  });
  const selection = { kind: "replay", seed: 1, property: "old.filter", unit: "random seed: generated" } as const;
  const next: string[] = [];
  const page = (path: string, count: number) =>
    examples({ runs: 32, arbitrary }, { ...selection, path }, 1, count, p => next.push(p));
  for (const example of page("3:1:3", 1)) {
    if (example.path === "3:1:4") break;
  }
  assert.deepEqual(calls.splice(0), [["3:1:3", 1], ["3:1:4", 1]]);
  assert.deepEqual([...page("3:1:3", 0)].map(t => t.path), ["3:1:3"]);
  assert.deepEqual(calls.splice(0), [["3:1:3", 1]]);
  assert.deepEqual(next, []);
  const first = [...page("3:1:3", 1)];
  assert.deepEqual(calls.splice(0), [["3:1:3", 1], ["3:1:4", 1], ["3:1:5", 1]]);
  assert.deepEqual(next, ["3:1:5"]);
  const last = [...page(next[0], 4)];
  assert.deepEqual([...first, ...last].map(t => t.history), fc.sample(keys, { seed: 1, path: "3:1:3", numRuns: 32 }));
  assert.deepEqual(calls, [["3:1:5", 1], ["3:1:6", 4], ["3:1:10", 1]]);
  assert.deepEqual(next, ["3:1:5"]);
});
