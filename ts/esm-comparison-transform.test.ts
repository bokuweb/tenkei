import assert from "node:assert/strict";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { instrumentEsmComparisons } from "./esm-comparison-transform.ts";
import type { EsmComparisonSite } from "./esm-comparison-transform.ts";

function moduleUrl(source: string): string {
  return `data:text/javascript,${encodeURIComponent(source)}`;
}

const runtimeUrl = moduleUrl(`
  export const calls = [];
  export function compareEsmSite(id, op, left, right) {
    calls.push([id, op, left, right]);
    switch (op) {
      case "===": return left === right;
      case "!==": return left !== right;
      case "<": return left < right;
      case "<=": return left <= right;
      case ">": return left > right;
      case ">=": return left >= right;
      default: throw new Error(op);
    }
  }
`);

function site(source: string, id: string, line: number, operator: string): EsmComparisonSite {
  const column = source.split("\n")[line - 1].indexOf(operator) + 1;
  assert.ok(column > 0);
  return { id, line, column };
}

test("instruments operators after the hashbang and directives without dropping comments", async () => {
  const source = [
    "#!/usr/bin/env node",
    '"use strict"',
    '"use client";',
    'const title = "🚀";',
    "export const accepted = title // left operand",
    "  === /* right operand */ '🚀';",
  ].join("\n");
  const id = 'status"\nwith \\ escapes';
  const transformed = instrumentEsmComparisons(source, "example.mjs", [
    site(source, id, 6, "==="),
  ], runtimeUrl);
  assert.match(transformed, /^#!\/usr\/bin\/env node\n"use strict"\n"use client";/);
  assert.match(transformed, /\/\/ left operand\n.*\/\* right operand \*\//);
  const { calls } = await import(runtimeUrl);
  calls.length = 0;
  assert.equal((await import(moduleUrl(transformed))).accepted, true);
  assert.deepEqual(calls, [[id, "===", "🚀", "🚀"]]);
});

test("runs nested selected comparisons in operand order with an unshadowed import", async () => {
  const source = String.raw`export const order = [];
const __tenkeiCompare1 = "module binding";
function run() {
  const __tenkeiCompar\u0065 = "function binding";
  const operand = n => (order.push(n), n);
  return(operand(2))<operand(1)<operand(3);
}
export const accepted = run();`;
  const left = site(source, "left", 6, "<");
  const outer = site(source, "outer", 6, "<operand(3)");
  const transformed = instrumentEsmComparisons(source, "nested.js", [outer, left], runtimeUrl);
  const { calls } = await import(runtimeUrl);
  calls.length = 0;
  const { accepted, order } = await import(moduleUrl(transformed));
  assert.equal(accepted, true);
  assert.deepEqual(order, [2, 1, 3]);
  assert.deepEqual(calls, [
    ["left", "<", 2, 1],
    ["outer", "<", false, 3],
  ]);
});

test("preserves strip-types syntax, UTF-16 columns and statement boundaries", async () => {
  const source = [
    'let result: boolean',
    'let value = 0',
    'const reset = () => { value = 1 }',
    'reset()',
    'result = "🚀".length >= value',
    'value < 3',
    'export { result, value }',
  ].join("\n");
  const transformed = instrumentEsmComparisons(source, "typed.mts", [
    site(source, "with unicode", 5, ">="),
    site(source, "statement", 6, "<"),
  ], runtimeUrl);
  const { calls } = await import(runtimeUrl);
  calls.length = 0;
  const { result, value } = await import(moduleUrl(stripTypeScriptTypes(transformed)));
  assert.equal(result, true);
  assert.equal(value, 1);
  assert.deepEqual(calls, [["with unicode", ">=", 2, 1], ["statement", "<", 1, 3]]);
});

test("rejects stale, duplicate and unsupported site declarations", () => {
  const source = "1 < 2; // 1 > 2\n1 == 1; 3 !== 4";
  const first = site(source, "first", 1, "<");
  const second = site(source, "second", 2, "!==");
  const transform = (sites: EsmComparisonSite[]) => instrumentEsmComparisons(source, "bad.js", sites, runtimeUrl);
  assert.throws(() => transform([first, { ...first, id: "same-location" }]), /Duplicate ESM comparison site/);
  assert.throws(() => transform([first, { ...second, id: first.id }]), /Duplicate ESM comparison site/);
  assert.throws(() => transform([site(source, "loose", 2, "==")]), /Unsupported operator/);
  assert.throws(() => transform([site(source, "comment", 1, ">")]), /No comparison operator/);
  assert.throws(() => transform([{ ...second, column: second.column + 1 }]), /No comparison operator/);
  assert.throws(() => transform([{ ...first, line: 0 }]), /Invalid ESM comparison site/);
  assert.throws(() => instrumentEsmComparisons("1 < (2", "bad.js", [first], runtimeUrl), SyntaxError);
  assert.equal(transform([]), source);
});
