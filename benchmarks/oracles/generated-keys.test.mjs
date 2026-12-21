import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { anchorScanner, candidates } from "../../npm/dist/npm/gap-catalog.js";
import { analyzeInDaemon, stopDaemon } from "../../npm/dist/npm/gap-daemon.js";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import ts from "typescript";
import mutationSwitch from "./node_modules/@tanstack/oracles/oracle-gaps/mutation-switch.cjs";
import { instrument } from "./node_modules/@tanstack/oracles/oracle-gaps/schemata.mjs";
import { catalog, compareFile, reference } from "./generated-keys.mjs";

const wasm = await loadTenkei();
const source = "src/値.ts";

test("match upstream keys and sites across owners, nested expressions and Unicode", () => {
  const text = [
    "class Box extends Base {",
    "  constructor(x = true) { log(x); super(init(x)); log(x); }",
    "  #check(x) { if (!x) return false; return x?.[0]?.value >= 1; }",
    "}",
    "export const 値 = n => f(g(n), g(n));",
    "function run(n) { while (n > 0) n--; return { ok: true, n: n + 1 }; }",
    "function maybe(s) { if (true) return s?.f?.(); while(false) s(); }",
    "const optional = s => s?.f?.();",
    "exports.test = x => /a/.test(x);",
    "module.exports = function(x) { return f(x); };",
  ].join("\n");
  const { sites, unexpected } = compareFile(wasm, source, text);
  assert.ok(sites.length >= 15);
  assert.deepEqual(sites.filter(s => !s.matched || s.invalid), []);
  assert.deepEqual(unexpected, []);
  assert.ok(sites.some(s => s.key.endsWith("~3")));
  assert.ok(sites.some(s => s.key.includes("#Box.#check:")));
});

test("duplicate keys survive formatting and keep their ordinal before filtering", () => {
  const text = "function f(){ log(1); log(1); }";
  const key = source + "#f:delete-call:log ( 1 ) ;~2";
  for (const body of [text, text.replace(" log(1); }", "\n log( /* fee */ 1 ); }")]) {
    const selected = catalog(wasm, source, body).filter(e => e.key === key);
    assert.equal(selected.length, 1);
    assert.equal(selected[0].start, body.lastIndexOf("log"));
  }
});

test("returning undefined preserves effects, replacing the call and legacy replay skip them", () => {
  const text = "function f(log) { return log(); }";
  const raw = JSON.parse(wasm.analyzeOracleSource(source, text));
  const old = candidates(source, raw.edits)[0];
  const { edits, extra } = JSON.parse(wasm.analyzeOracleSource(source, text, anchorScanner(import.meta.dirname)));
  const replay = candidates(source, edits).find(e => e.legacyKey === old.key);
  assert.equal(replay.id, old.id);
  assert.equal(replay.replacement, old.replacement);
  function calls({ start, end, replacement }) {
    let count = 0;
    const f = Function(text.slice(0, start) + replacement + text.slice(end) + ";return f")();
    assert.equal(f(() => ++count), undefined);
    return count;
  }
  const both = candidates(source, edits.concat(extra));
  assert.deepEqual(both.map(calls), [0, 1]);
  assert.equal(calls(replay), 0);
});

test("daemon cache separates legacy and Vitest keys for the same file", async () => {
  const pkg = mkdtempSync(join(import.meta.dirname, "keys-"));
  try {
    const text = "function f(n) { return n + 1; }";
    for (const vitest of [false, true, false]) {
      const result = await analyzeInDaemon(pkg, source, text, vitest);
      assert.equal(result, wasm.analyzeOracleSource(source, text, vitest ? anchorScanner(pkg) : undefined));
    }
  } finally {
    await stopDaemon(pkg);
    rmSync(pkg, { recursive: true, force: true });
  }
});

test("each upstream operator preserves the same result and order of effects", () => {
  const text = `function run(n, obj, log) {
    log("start");
    if (!log(n < 1)) log("branch");
    while (n > 0) { log(n); n--; }
    return { ok: true, count: n + 1, value: obj?.value };
  }`;
  const { code } = instrument(ts, source, text, source);
  const edits = new Map(catalog(wasm, source, text).map(e => [e.key, e]));
  const upstream = reference(source, text);
  assert.equal(new Set(upstream.map(m => m.operator)).size, 12);
  function observe(body, active, n, obj) {
    const events = [];
    const hooks = mutationSwitch({ active, hit() {}, infect() {}, outcome() {} });
    const run = Function("globalThis", body + ";return run")({ __oracleGaps: hooks });
    const log = value => { events.push(value); return value; };
    try { return { value: run(n, obj, log), events }; }
    catch (error) { return { error: error.name, events }; }
  }
  for (const { key, number } of upstream) {
    const { start, end, replacement } = edits.get(key);
    const changed = text.slice(0, start) + replacement + text.slice(end);
    for (const [n, obj] of [[0, null], [1, { value: 3 }]]) {
      assert.deepEqual(observe(changed, null, n, obj), observe(code, number, n, obj), key);
    }
  }
});
