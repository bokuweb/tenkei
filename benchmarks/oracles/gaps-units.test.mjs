import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import test from "node:test";
import { functionsIn } from "./node_modules/oracles9/oracle-gaps/owners.mjs";
import { loadTenkei } from "../../npm/dist/npm/node.js";

const ts = createRequire(import.meta.url)("../../node_modules/typescript");
const wasm = await loadTenkei();
const unit = (name, start, end) => name + " " + start + "-" + end;

const differences = [];
function compare(file, text) {
  const tree = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  // TypeScript includes export and closing punctuation, which hold no mutation.
  const skip = fn => fn.start + text.slice(fn.start, fn.end).match(/^(export\s+(default\s+)?(\((?=\())*)?/)[0].length;
  const end = fn => fn.start + text.slice(fn.start, fn.end).replace(/^(export default.*?)\)*;$/s, "$1").length;
  const theirs = functionsIn(ts, tree).map(fn => unit(fn.name, skip(fn), end(fn)));
  const bytes = Buffer.from(text);
  const at = offset => bytes.subarray(0, offset).toString().length;
  const ours = JSON.parse(wasm.analyzeOracleSource(file, text)).units.map(fn => unit(fn.name, at(fn.start), at(fn.end)));
  for (const [side, a, b] of [["only Tenkei", ours, theirs], ["only upstream", theirs, ours]]) {
    for (const name of a) if (!b.includes(name)) differences.push(`${side}: ${name} in ${file === "case.ts" ? text : file}`);
  }
  return ours.length;
}

test("every form of function and module data has the same name and range", () => {
  for (const text of [
    "/* 税 */ export function run() { function inner() {} return inner; }",
    "export const run = () => 1, TABLE = { read() { return 1; }, write: () => 2, [key]: 3 };",
    "export const run = async function named() {};",
    "export default function () { return 1; }",
    "export default function run() { return 1; }",
    "export default () => 1;",
    "export default (() => 1);",
    "export default { read() {} };",
    "export default class { sum() {} }",
    "export class Cart { constructor() {} #tax() {} get total() { return 1; } set total(n) {} static of = () => 1; plain = 1; ['x']() {} }",
    "const Named = class { sum() {} };",
    "module.exports = function () {};",
    "module.exports.run = () => 1; exports.stop = function () {}; exports.default = () => 2;",
    "module.exports = exports = () => 1;",
    "exports.run = (() => 1);",
    "function f() { const local = 1; const g = () => local; let h; h = () => 2; return g; }",
    "export function over(a: string): void; export function over(a: number): void; export function over(a: any) {}",
    "abstract class A { abstract sum(): number; run(): number { return 1; } }",
    "const { a, b } = { a: () => 1, b: 2 }; let later;",
    "for (const x of [1]) { const y = () => x; } { const z = 1; }",
    "namespace N { export function f() {} export const T = 1; }",
    "const wrapped = ((n: number) => n) as (n: number) => number;",
    "const parens = (() => 1);",
    "class P { 'quoted'() {} 12() {} 'field' = () => 1; accessor a = () => 1; }",
    "const o = { 'quoted': () => 1, 12: () => 2, get g() { return 1; }, async *gen() {} };",
  ]) compare("case.ts", text);
  assert.deepEqual(differences.splice(0), []);
});

test("names and ranges agree on published sources", t => {
  const root = import.meta.dirname;
  const files = globSync(["node_modules/oracles9/oracle-gaps/*.mjs", "node_modules/oracles9/src/*.ts",
    "node_modules/{queuefixed,limitB}/**/*.js", "node_modules/qsfixed/lib/*.js", "../../ts/*.ts", "../../npm/*.ts"],
  { cwd: root, exclude: ["**/node_modules/*/node_modules/**"] });
  let units = 0;
  for (const file of files) units += compare(file, readFileSync(join(root, file), "utf8"));
  assert.deepEqual(differences.splice(0), []);
  assert.ok(files.length > 40 && units > 500, `${files.length} files, ${units} units`);
  t.diagnostic(`${files.length} files, ${units} units`);
});
