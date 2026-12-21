import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { runInNewContext } from "node:vm";
import { createCampaign } from "./campaign.ts";
import type { CampaignBindings, DriverFactory } from "./campaign.ts";
import { encodeOracleComparison, encodeOracleData, OracleDataError, enumeratedHistoryName, observationKey, validateObservation } from "./data.ts";
import type { Mismatch, OracleBindings } from "./index.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: await readFile(resolve(directory, "tenkei_bg.wasm")) });
const bindings: OracleBindings & CampaignBindings = wasm;
const law = "rich observation";

function compare(expected: unknown, actual: unknown): Mismatch | null {
  return JSON.parse(bindings.compareObservations(JSON.stringify({
    law, expected: [encodeOracleData(expected)], actual: [encodeOracleData(actual)],
  })));
}

test("the real Wasm comparator preserves extended primitive identity without tag collisions", () => {
  const values = [
    undefined, null, true, false, -0, 0, NaN, -Infinity, Infinity, 1n, 1,
    "NaN", "undefined", ["undefined"], ["number", "NaN"], "",
    "\ud800", "\ud801", "\\ud800", "💾",
    2 ** 53, 2 ** 53 + 2, 2 ** 53 + 4,
  ];
  for (const [index, expected] of values.entries()) {
    assert.equal(compare(expected, expected), null);
    for (const actual of values.slice(index + 1)) {
      assert.notEqual(compare(expected, actual), null, JSON.stringify({
        expected: encodeOracleData(expected), actual: encodeOracleData(actual),
      }));
    }
  }
  assert.notEqual(compare({ "\ud800": 0 }, { "\\ud800": 0 }), null);
  assert.equal(compare({ "\ud800": 0 }, { "\ud800": 0 }), null);
  assert.notEqual(compare(Number.MIN_VALUE, 0), null);
});

test("order matters for object keys, Map entries, Set members and arrays", () => {
  assert.notEqual(compare({ a: 1, b: 2 }, { b: 2, a: 1 }), null);
  assert.notEqual(compare(new Map([["a", 1], ["b", 2]]), new Map([["b", 2], ["a", 1]])), null);
  assert.notEqual(compare(new Set([1n, 2n]), new Set([2n, 1n])), null);
  assert.notEqual(compare([1, 2], [2, 1]), null);
  assert.notEqual(compare({ value: undefined }, {}), null);
  const nullPrototype = Object.assign(Object.create(null), { a: [1, 2], b: new Map() });
  assert.equal(compare(nullPrototype, { a: [1, 2], b: new Map() }), null);
  const shared = { done: undefined };
  assert.equal(compare([shared, shared], [{ done: undefined }, { done: undefined }]), null);
});

test("intrinsic objects from another realm encode the same way, including Error causes", () => {
  const crossRealm: unknown = runInNewContext(`({
    list: [1n, undefined],
    graph: new Map([[{ slot: 1 }, new Set([NaN, Infinity])]]),
    fault: new TypeError("failed", { cause: "disk" })
  })`);
  assert.equal(compare(crossRealm, {
    list: [1n, undefined],
    graph: new Map([[{ slot: 1 }, new Set([NaN, Infinity])]]),
    fault: new TypeError("failed", { cause: "disk" }),
  }), null);
  assert.notEqual(compare(new TypeError("failed"), new RangeError("failed")), null);
  assert.notEqual(compare(new Error("failed", { cause: 1 }), new Error("failed", { cause: 2 })), null);
});

test("AggregateError preserves its causes and ignores stack without reading accessors", () => {
  let reads = 0;
  const primary = new RangeError("stock");
  const cleanup = new Error("cleanup");
  const expected = new AggregateError([primary, cleanup], "both", { cause: undefined });
  const actual = new AggregateError([primary, cleanup], "both", { cause: undefined });
  Object.defineProperty(actual, "stack", { get() { reads += 1; return "ignored"; } });
  assert.equal(compare(expected, actual), null);
  assert.equal(reads, 0);
  assert.notEqual(compare(expected, new AggregateError([cleanup, primary], "both", { cause: undefined })), null);
  assert.notEqual(compare(expected, new AggregateError([primary, cleanup], "both")), null);
  Object.defineProperty(actual, "name", { get() { reads += 1; return "ignored"; } });
  assert.throws(() => encodeOracleData(actual), (error) =>
    error instanceof OracleDataError && /\$\.name.*accessor/.test(error.message));
  assert.equal(reads, 0);
});

test("rejects unsupported graphs without running getter, Proxy or user iterator code", () => {
  let reads = 0;
  const userCode = () => { reads += 1; throw new Error("unexpected user code"); };
  const accessor = Object.defineProperty({}, "has space", { enumerable: true, get: userCode });
  const proxy = new Proxy({}, { get: userCode, getPrototypeOf: userCode, ownKeys: userCode });
  const arr = [0];
  Object.defineProperty(arr, "0", { enumerable: true, get: userCode });
  const map = new Map();
  Object.defineProperty(map, "entries", { get: userCode });
  class CustomMap extends Map {}
  const cyclic: { next?: unknown } = {};
  cyclic.next = cyclic;
  for (const [value, diagnostic] of [
    [{ item: accessor }, /\$\.item\["has space"\].*accessor/],
    [{ item: proxy }, /\$\.item.*proxies/],
    [Object.create(proxy), /\$.*proxy prototypes/],
    [arr, /\$\[0\].*accessor/],
    [map, /\$.*intrinsic Map/],
    [new CustomMap(), /\$.*intrinsic Map/],
    [new DOMException("closed"), /\$.*DOMException/],
    [new class Counter {}(), /\$.*plain object/],
    [() => null, /\$.*function/],
    [Symbol("secret"), /\$.*symbol/],
    [{ [Symbol.iterator]: userCode }, /\$.*symbol keys/],
    [Array(1), /\$.*sparse/],
    [Object.assign([0], { extra: 1 }), /\$.*extra array/],
    [Object.defineProperty({}, "secret", { value: 0 }), /\$\.secret.*hidden/],
    [cyclic, /\$\.next.*cyclic/],
  ] as const) {
    assert.throws(() => encodeOracleData(value), (error) =>
      error instanceof OracleDataError && diagnostic.test(error.message));
  }
  assert.equal(reads, 0);
});

test("an opt-in campaign compares rich expected and observed values without changing its JSON history", async () => {
  const history = { id: "ordered todo response", commands: ["save"] };
  const expected = new Map<string, bigint | undefined>([["revision", 2n], ["previous", undefined]]);
  const model = () => [{ step: 0, name: "saved", expected: encodeOracleData(expected) }];
  const factory = (observed: unknown): DriverFactory => () => async (command) => {
    assert.equal(command, "save");
    return { value: encodeOracleData(observed), reached: ["saved"] };
  };
  const passing = createCampaign(bindings, model, factory(new Map(expected)));
  assert.deepEqual(await passing.evaluate(law, history), {
    ok: true, value: { reach: { saved: 1 }, violation: null },
  });
  const reordered = createCampaign(bindings, model, factory(new Map([...expected].reverse())));
  const result = await reordered.evaluate(law, history);
  assert.ok(result.ok);
  assert.equal(result.value.violation?.checkpoint, "saved");
  assert.equal(result.value.violation?.mismatch.law, law);
  assert.equal(result.value.violation?.mismatch.step, 0);
});

test("comparison snapshots ignore insertion order and retain array order and duplicate structural keys", () => {
  const left = new Map([[{ id: 1 }, new Set([2n, 1n])], [{ id: 1 }, new Set([0n])]]);
  const right = new Map([[{ id: 1 }, new Set([0n])], [{ id: 1 }, new Set([1n, 2n])]]);
  assert.deepEqual(encodeOracleComparison({ left, other: undefined }),
    encodeOracleComparison({ other: undefined, left: right }));
  assert.notDeepEqual(encodeOracleComparison(left), encodeOracleComparison(new Map([...right].slice(1))));
  assert.notDeepEqual(encodeOracleComparison([left, null]), encodeOracleComparison([null, right]));
  assert.notDeepEqual(encodeOracleComparison(-0), encodeOracleComparison(0));
  assert.notDeepEqual(encodeOracleComparison(undefined), encodeOracleComparison(null));
  assert.throws(() => encodeOracleComparison(new Set([Symbol()])), OracleDataError);
});

test("deep observations report the encoding limit for publication and comparison", () => {
  let value: unknown = null;
  for (let i = 0; i < 20_000; i++) value = { next: value };
  for (const encode of [encodeOracleData, encodeOracleComparison]) {
    assert.throws(() => encode(value), error =>
      error instanceof OracleDataError && /the framework's encoding limit/.test(error.message) && error.cause instanceof RangeError);
  }
});

test("Vitest reports an encoding limit separately from invalid observation data", () => {
  let value: unknown = null;
  for (let i = 0; i < 20_000; i++) value = { next: value };
  assert.throws(() => validateObservation(value, 1, "saved"), {
    name: "OracleEncodingLimitError",
    message: `observation 1 ("saved"): the value is deeper or larger than the framework's encoding limit`,
  });
});

test("Vitest observation diagnostics identify the checkpoint, path and invalid value without reading it", () => {
  let reads = 0;
  const trap = () => { reads++; throw new Error("unexpected access"); };
  const proxied = new Proxy(class {}, { get: trap, getOwnPropertyDescriptor: trap });
  const cyclic: { self?: unknown } = {};
  cyclic.self = cyclic;
  for (const [reason, detail] of [
    [cyclic, ".reason.self: a cycle"],
    [Object.create({ constructor: proxied }), ".reason: an instance of a proxied class"],
    [new class Box {}(), ".reason: Box"],
    [Object.assign(Array(2), { extra: 1 }), ".reason: a sparse array"],
    [Object.assign([0], { extra: 1 }), ".reason.extra: a property on an array"],
    [Object.assign(new Map(), { meta: 0 }), ".reason.meta: a property on a Map"],
    [Object.defineProperty({}, "a.b", { get: trap }), '.reason["a.b"]: an accessor'],
  ] as const) {
    assert.throws(() => validateObservation({ reason }, 2, 'a"b'), {
      name: "OracleDataError",
      message: 'observation 2 ("a\\"b") ' + detail + " is not observation data",
    });
  }
  assert.equal(reads, 0);
});

test("enumerated case names retain value kinds and validate even with a label", () => {
  assert.equal(enumeratedHistoryName(new Map([["x", new Set([1n])]]), 0, false), 'Map{"x"=>Set{1n}}');
  assert.equal(enumeratedHistoryName(-0, 0, false), "-0");
  assert.throws(() => enumeratedHistoryName({ x: Symbol() }, 3, true), /history 3 \.x: a symbol is not history data/);
});

test("driver repeats distinguish key order and Error data but ignore sharing", () => {
  const key = (value: unknown) => observationKey(value, 0, "saved");
  assert.notDeepEqual(key({ a: 1, b: 2 }), key({ b: 2, a: 1 }));
  const failure = (id: number) => Object.assign(new Error("failed"), { id });
  assert.notDeepEqual(key(failure(1)), key(failure(2)));
  assert.deepEqual(key(new Error()), key(new Error("")));
  const item = { n: 1 };
  assert.deepEqual(key([item, item]), key([{ n: 1 }, { n: 1 }]));
  let graph: unknown = item;
  for (let i = 0; i < 40; i++) graph = [graph, graph];
  assert.deepEqual(key(graph), key(graph));
  assert.notDeepEqual(key([graph, 1]), key([graph, 2]));
});
