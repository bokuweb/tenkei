import assert from "node:assert/strict";
import { test } from "node:test";
import { Arbitrary } from "../../npm/law-arbitrary.ts";
import { examples, type GeneratedHistories, type Source } from "../../npm/law-histories.ts";

const broad = { kind: "broad", seed: 42 } as const;

function replay(source: Source<number>, unit: string | null, path: string, seed = 42) {
  return [...examples(source, { kind: "replay", seed, property: "count", unit, path }, seed)];
}

function histories(): GeneratedHistories<number> {
  const arbitrary = new Arbitrary(() => 0, n => [0, n - 1]);
  arbitrary.sample = (seed, i = 0) => seed * 10 + i;
  return {
    arbitrary, runs: 2, fixedSeeds: [17], fixed: [{ name: "one", history: 1 }],
    bases: 1, drawnBases: 1,
    constructed: ["first", "next"].map(name => ({ name, enters: [], build: (n: number) => -n })),
  };
}

test("fixed histories, fixed seeds and drawn bases keep their order and replay inputs", () => {
  const source = histories();
  const all = [...examples(source, broad, 42)];
  assert.deepEqual(all.map(e => [e.history, e.route]), [
    [1, "fixed history"], [170, "fixed seed"], [171, "fixed seed"],
    [-170, "fixed seed"], [-421, "random seed"], [-180, "fixed seed"], [-431, "random seed"],
    [420, "random seed"], [421, "random seed"],
    [-420, "random seed"], [-421, "random seed"], [-430, "random seed"], [-431, "random seed"],
  ]);
  for (const { unit, path, seed, history } of all) {
    const selected = replay(source, unit!, path, seed);
    assert.deepEqual(selected.map(e => [e.history, e.route]), [[history, "fixed history"]]);
  }
  const [reduced] = replay(source, "random seed: next", "1:1:1");
  assert.equal(reduced.history, -429);
  assert.equal(reduced.path, "1:1:1");
  assert.throws(() => replay(source, "random seed: next", "1:2"), /absent shrink/);
});

test("fixed and enumerated replay reject mismatched units, indices and shrink paths", () => {
  const finite = { enumerated: [9, 7] };
  assert.deepEqual(replay(finite, null, "1"), [
    { history: 7, path: "1", seed: 42, route: "case", ref: { enumerated: 1 } },
  ]);
  assert.throws(() => replay(finite, "random seed: generated", "1"), /Replay/);
  assert.throws(() => replay(finite, null, "1:0"), /Replay/);
  assert.throws(() => replay(histories(), "fixed history: one", "1"), /Replay/);
  assert.throws(() => replay(histories(), "fixed history: one", "0:0"), /Replay/);
});

test("large budgets stay lazy and overflowing ranges fail before any sample", () => {
  const source = histories();
  source.runs = 0xffff_ffff;
  let calls = 0;
  source.arbitrary.sample = (_, i = 0) => { calls++; return i; };
  assert.equal(replay(source, "random seed: generated", "4294967294")[0].history, 4294967294);
  assert.equal(calls, 1);
  assert.throws(() => replay(source, "random seed: generated", "4294967295"), /Replay/);
  assert.throws(() => examples({ ...source, runs: 2 ** 32 }, broad, 42).next(), /u32/);
  assert.throws(() => examples({ ...source, bases: 0xffff_ffff }, broad, 42).next(), /budget/);
  assert.equal(calls, 1);
});
