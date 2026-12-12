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
  export function negateEsmSite(id, value) {
    calls.push([id, "!", value]);
    return !value;
  }
  export function booleanEsmSite(id, value) {
    calls.push([id, "boolean", value]);
    return value;
  }
  export const logicalValue = value => value[0];
  export const logicalEsmSite = (_, op) => left =>
    (op === "&&" ? !!left : op === "||" ? !left : left == null) ? undefined : [left];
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

test("preserves mixed nesting, unary operator trivia and boolean expression boundaries", async () => {
  const source = [
    "type Flag = true",
    "const run = () => undefined",
    "run()",
    "true",
    "export const result: Flag = !/* original operand */!true === true",
    "export const property = { false: true }",
    "export const construct = () => new false()",
    "export const boxed = new false.constructor(1)",
    'export const computed = new true["constructor"](0)',
    "export const assertedReceiver = new false!.constructor(1)",
    "export const assertedConstructor = new false.constructor!(1)",
  ].join("\n");
  const position = (line: number, token: string): number => source.split("\n")[line - 1].indexOf(token) + 1;
  const transformed = instrumentEsmComparisons(source, "mixed.mts", [
    site(source, "statement", 4, "true"),
    site(source, "outer", 5, "!/*"),
    { id: "inner", line: 5, column: position(5, "!true") },
    { id: "operand", line: 5, column: position(5, "!true") + 1 },
    site(source, "comparison", 5, "==="),
    { id: "right", line: 5, column: position(5, "=== true") + 4 },
    site(source, "value", 6, "true"),
    site(source, "constructor", 7, "false"),
    site(source, "property constructor", 8, "false"),
    site(source, "computed constructor", 9, "true"),
    site(source, "asserted receiver", 10, "false"),
    site(source, "asserted constructor", 11, "false"),
  ], runtimeUrl);
  assert.match(transformed, /type Flag = true/);
  assert.match(transformed, /\/\* original operand \*\//);
  const { calls } = await import(runtimeUrl);
  calls.length = 0;
  const { result, property, construct, boxed, computed, assertedReceiver, assertedConstructor } =
    await import(moduleUrl(stripTypeScriptTypes(transformed)));
  assert.equal(result, true);
  assert.deepEqual(property, { false: true });
  assert.equal(boxed.valueOf(), true);
  assert.equal(computed.valueOf(), false);
  assert.equal(assertedReceiver.valueOf(), true);
  assert.equal(assertedConstructor.valueOf(), true);
  assert.throws(construct, TypeError);
  assert.deepEqual(calls, [
    ["statement", "boolean", true],
    ["operand", "boolean", true],
    ["inner", "!", true],
    ["outer", "!", false],
    ["right", "boolean", true],
    ["comparison", "===", true, true],
    ["value", "boolean", true],
    ["property constructor", "boolean", false],
    ["computed constructor", "boolean", true],
    ["asserted receiver", "boolean", false],
    ["asserted constructor", "boolean", false],
    ["constructor", "boolean", false],
  ]);
});

test("rejects stale, duplicate and unsupported site declarations", () => {
  const source = "1 < 2; // 1 > 2\n1 == 1; 3 !== 4\ntype Flag = true";
  const first = site(source, "first", 1, "<");
  const second = site(source, "second", 2, "!==");
  const transform = (sites: EsmComparisonSite[]) => instrumentEsmComparisons(source, "bad.js", sites, runtimeUrl);
  assert.throws(() => transform([first, { ...first, id: "same-location" }]), /Duplicate ESM comparison site/);
  assert.throws(() => transform([first, { ...second, id: first.id }]), /Duplicate ESM comparison site/);
  assert.throws(() => transform([site(source, "loose", 2, "==")]), /Unsupported operator/);
  assert.throws(() => transform([site(source, "comment", 1, ">")]), /No supported ESM mutation site/);
  assert.throws(() => transform([{ ...second, column: second.column + 1 }]), /No supported ESM mutation site/);
  assert.throws(() => instrumentEsmComparisons(source, "bad.mts", [site(source, "literal type", 3, "true")],
    runtimeUrl), /No supported ESM mutation site/);
  assert.throws(() => transform([{ ...first, line: 0 }]), /Invalid ESM comparison site/);
  assert.throws(() => instrumentEsmComparisons("1 < (2", "bad.js", [first], runtimeUrl), SyntaxError);
  assert.equal(transform([]), source);
});

test("emits nested logical and point mutations without duplicating source operands", async () => {
  const source = [
    'const mark = (value: unknown) => value',
    'mark(1)',
    'false && mark(2)',
    'export const result = false || 0 < +!true && mark("right")',
    'export const captured = null ?? !false',
  ].join("\n");
  const selections = [
    site(source, "statement", 3, "&&"),
    site(source, "or", 4, "||"),
    site(source, "and", 4, "&&"),
    site(source, "cmp", 4, "<"),
    site(source, "not", 4, "!"),
    site(source, "true", 4, "true"),
    site(source, "nullish", 5, "??"),
    site(source, "not-right", 5, "!"),
    site(source, "false", 5, "false"),
  ];
  const transformed = instrumentEsmComparisons(source, "logical.mts", selections, runtimeUrl);
  assert.equal(transformed.match(/mark\("right"\)/g)?.length, 1);
  const { result, captured } = await import(moduleUrl(stripTypeScriptTypes(transformed)));
  assert.equal(result, false);
  assert.equal(captured, true);
});
