// Differential test of `tenkei/oracles/declarations` and `tenkei lint` against
// @tanstack/oracles 0.0.9 and @tanstack/eslint-plugin-oracles 0.0.2.
// Build Tenkei first. TANSTACK_ORACLES_CHECKOUT=<dir> adds every *.oracle*.test.* file under it.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { globSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { Linter } from "eslint";
import { declarationsOf as upstream } from "oracles9/declarations";
import { declarationsOf } from "../../npm/dist/npm/declarations.js";
import { loadTenkei } from "../../npm/dist/npm/node.js";

// The 0.0.2 rules import the reader of @tanstack/oracles, which this package pins to 0.0.7.
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier === "@tanstack/oracles/declarations" ? "oracles9/declarations" : specifier,
      specifier === "@tanstack/oracles/declarations" ? { ...context, parentURL: import.meta.url } : context),
});
const { default: owns } = await import("oracleslint2/rules/owns");
const { default: lawBlock } = await import("oracleslint2/rules/law-block");
const wasm = await loadTenkei();

const call = options => `oracleProperty(${options})`;
const SOURCES = {
  "no calls": `export const x = 1`,
  "no argument": call(``),
  "plain list": call(`{ id: 'x', owns: ['a', "b", \`c\`] }`),
  "no owns": call(`{ id: 'x' }`),
  "empty list": call(`{ owns: [] }`),
  "empty spread": `const none = []; ${call(`{ owns: [...none, ...[]] }`)}`,
  "two keys one empty": call(`{ owns: [], 'owns': ['a'] }`),
  "two keys both empty": call(`{ owns: [], "owns": [] }`),
  "parentheses": call(`(({ owns: (['a']) }))`),
  "as": call(`{ owns: ['a'] as const } as object`),
  "satisfies": call(`{ owns: ['a' satisfies string] } satisfies object`),
  "non-null": `const o = { owns: ['a'] }; ${call(`o!`)}`,
  "angle cast": call(`<any>{ owns: <string[]>['a'] }`),
  "quoted keys": `${call(`{ 'owns': ['a'] }`)}; ${call(`{ "\\u006fwns": ['b'] }`)}`,
  "computed string": call(`{ ['owns']: ['a'] }`),
  "computed template": call(`{ [\`owns\`]: ['a'] }`),
  "computed const": `const KEY = 'owns' as const; ${call(`{ [KEY]: ['a'] }`)}`,
  "computed literals": call(`{ [0]: 1, [1n]: 1, [true]: 1, [false]: 1, [null]: 1, [/owns/]: 1 }`),
  "computed unknown": `let k = 'owns'; ${call(`{ [k]: ['a'] }`)}`,
  "computed substitution": call(`{ [\`ow\${'ns'}\`]: ['a'] }`),
  "computed operator": call(`{ ['ow' + 'ns']: ['a'] }`),
  "computed negative": call(`{ [-1]: ['a'] }`),
  "computed undefined": call(`{ [undefined]: ['a'] }`),
  "numeric and similar keys": call(`{ 0: 1, ownsX: ['a'], 'Owns': [] }`),
  "shorthand": `const owns = ['a']; ${call(`{ owns }`)}`,
  "shorthand parameter": `export function r(owns) { ${call(`{ owns }`)} }`,
  "method": call(`{ owns() {} }`),
  "getter": call(`{ get owns() { return ['a'] } }`),
  "arrow value": call(`{ owns: () => ['a'] }`),
  "call value": call(`{ owns: lists() }`),
  "string value": call(`{ owns: 'a' }`),
  "bad entry": call(`{ owns: ['a', name, 1] }`),
  "template entry": call("{ owns: [`a${1}`] }"),
  "operator entry": call(`{ owns: ['a' + 'b'] }`),
  "escaped entry": call(`{ owns: ["a\\\\b\\n\\"c'", '\\u0000'] }`),
  "hole entry": call(`{ owns: [, 'a'] }`),
  "const entries": `const A = 'a'; const L = [A, 'b']; ${call(`{ owns: [...L, A] }`)}`,
  "unreadable list spread": call(`{ owns: [...others] }`),
  "object spread": `const base = { owns: ['a'] }; ${call(`{ ...base, id: 'x' }`)}`,
  "spread without owns": `const base = { id: 'b' }; ${call(`{ ...base }`)}`,
  "opaque spread": `export function r(o) { ${call(`{ ...o, id: 'x' }`)} }`,
  "opaque spread with empty list": `export function r(o) { ${call(`{ ...o, owns: [] }`)} }`,
  "spread of call": call(`{ ...make() }`),
  "shared spreads": `const a = { owns: ['a'] }; const b = { ...a }; ${call(`{ ...a, ...b, ...a }`)}`,
  "doubling spreads": [`const o0 = { owns: ['a'] }`,
    ...Array.from({ length: 40 }, (_, i) => `const o${i + 1} = { ...o${i}, ...o${i} }`), call(`o40`)].join("\n"),
  "options const": `const options = { owns: ['a'] }; ${call(`options`)}`,
  "const declared later": `const run = () => ${call(`options`)}\nconst options = { owns: ['a'] }`,
  "exported const": `export const options = { owns: ['a'] }; ${call(`options`)}`,
  "let": `let options = {}; ${call(`options`)}`,
  "var": `var options = {}; ${call(`options`)}`,
  "nested var": `const options = {}; export function r() { if (1) { var options } ${call(`options`)} }`,
  "const without value": `declare const options: object; ${call(`options`)}`,
  "await using": `await using options = { owns: ['a'] }; ${call(`options`)}`,
  "using": `using options = { owns: ['a'] }; ${call(`options`)}`,
  "import": `import options from './o'; ${call(`options`)}`,
  "destructured const": `const { options } = { options: {} }; ${call(`options`)}`,
  "array destructured": `const o = {}; export function r() { const [o] = [{}]; ${call(`o`)} }`,
  "hidden by let": `const o = {}; { let o; ${call(`o`)} }`,
  "hidden by const": `const o = {}; { const o = { owns: ['a'] }; ${call(`o`)} }`,
  "hidden by parameter": `const o = {}; export const r = (o) => ${call(`o`)}`,
  "hidden by rest parameter": `const o = {}; export function r(...o) { ${call(`o`)} }`,
  "hidden by pattern parameter": `const o = {}; export function r({ p: [o] }) { ${call(`o`)} }`,
  "parameter default": `const o = {}; export function r(o, x = ${call(`o`)}) {}`,
  "method parameter": `const o = {}; class C { m(o) { ${call(`o`)} } }`,
  "constructor parameter property": `const o = {}; class C { constructor(private o: object) { ${call(`o`)} } }`,
  "hidden by function": `const o = {}; { function o() {} ${call(`o`)} }`,
  "hidden by class": `const o = {}; { class o {} ${call(`o`)} }`,
  "function expression name": `const o = {}; (function o() { ${call(`o`)} })`,
  "catch": `const o = {}; try {} catch (o) { ${call(`o`)} }`,
  "catch pattern": `const o = {}; try {} catch ({ o }) { ${call(`o`)} }`,
  "for let": `const o = {}; for (let o = 0; o < 1; o++) ${call(`o`)}`,
  "for const": `const o = {}; for (const o = { owns: ['a'] }; ; ) { ${call(`o`)} }`,
  "for of": `const o = {}; for (const o of [1]) ${call(`o`)}`,
  "for of right side": `const o = {}; for (const o of [${call(`o`)}]) {}`,
  "for in": `const o = {}; for (const o in {}) ${call(`o`)}`,
  "switch clause": `const o = {}; switch (1) { case 0: const o = { owns: ['a'] }; break; case 1: ${call(`o`)} }`,
  "switch default": `const o = { owns: ['a'] }; switch (1) { case 0: ${call(`o`)}; break; default: let o }`,
  "switch discriminant": `const o = { owns: ['a'] }; switch (${call(`o`)}) { case 0: let o }`,
  "static block": `const o = {}; class C { static { const o = { owns: ['a'] }; ${call(`o`)} } }`,
  "namespace": `const o = {}; namespace N { const o = { owns: ['a'] }; ${call(`o`)} }`,
  "enum member": `const o = {}; enum E { A = ${call(`o`)} }`,
  "decorator": `@register({ owns: ['a'] }) class C {}`,
  "cycle": `const a = a; ${call(`a`)}`,
  "mutual cycle": `const a = b; const b = a; ${call(`a`)}`,
  "object cycle": `const a = { ...b }; const b = { ...a }; ${call(`a`)}`,
  "list cycle": `const a = [a]; ${call(`{ owns: a }`)}`,
  "wrapper call": `register('x', { owns: ['a'] })`,
  "wrapper options const": `const o = { owns: ['a'] }; register(o)`,
  "namespace wrapper": `h.register({ owns: ['a'] })`,
  "two objects": call(`{ owns: ['a'] }, { owns: ['b'] }`),
  "second argument only": call(`{}, { owns: [] }`),
  "spread argument": call(`...[{ owns: ['a'] }]`),
  "new is no call": `new Register({ owns: ['a'] })`,
  "optional call": `oracleProperty?.({ owns: ['a'] }); h?.register({ owns: ['b'] })`,
  "member call": `h.oracleProperty({})`,
  "parenthesized callee": `(oracleProperty)({ owns: ['a'] })`,
  "nested calls": `${call(`{ owns: ['a'], histories: register({ owns: ['b'] }) }`)}; f({ owns: ['c'] })({ owns: ['d'] })`,
  "expect": `expect(x).toEqual({ owns: ['a'] })`,
  "expect bad list": `expect(x).toEqual({ owns: lists() })`,
  "expect chains": `expect(x)['toEqual']({ owns: ['a'] }); expect(x)?.not.toEqual({ owns: ['b'] }); chai.expect(x).to.equal({ owns: ['c'] })`,
  "assert": `assert.deepEqual(x, { owns: ['a'] }); assertType({ owns: ['b'] }); expectTypeOf({ owns: ['c'] })`,
  "non-null breaks assertion": `expect(x)!.toEqual({ owns: ['a'] })`,
  "parenthesized assertion": `;(expect(x)).toEqual({ owns: ['a'] })`,
  "call inside assertion": `expect(${call(`{ owns: ['a'] }`)}).toBe(1)`,
  "aliased expect": `import { expect as check } from 'vitest'; check(x).toEqual({ owns: ['a'] })`,
  "node assert": `import a from 'node:assert'; import { deepEqual as eq } from 'assert/strict'; import * as s from 'assert'; a.equal(1, { owns: ['a'] }); eq(1, { owns: ['b'] }); s.ok({ owns: ['c'] })`,
  "other default import": `import a from './assert'; a.equal(1, { owns: ['a'] })`,
  "dynamic import": `import('x', { owns: ['a'] })`,
  "non-ascii before a call": `// 𝒜 日本語 é\nconst s = '😀'; ${call(`{ owns: ['ü😀'] }`)}; ${call(``)}`,
  "bom and crlf": `﻿// é\r\n${call(`{}`)}\r\n`,
  "jsx in js": [`const x = <a/>; ${call(`{ owns: ['a'] }`)}`, "t.oracle.test.js"],
  "tsx": [`const x = <a/>; ${call(`{ owns: ['a'] }`)}`, "t.oracle.test.tsx"],
};

const shape = ({ problem, ...rest }) => ({ ...rest, problem: problem !== undefined });

test("declarationsOf agrees with 0.0.9", () => {
  const failed = [];
  for (const [name, entry] of Object.entries(SOURCES)) {
    const [text, path = "t.oracle.test.ts"] = [entry].flat();
    try {
      assert.deepEqual(shape(declarationsOf(path, text)), shape(upstream(path, text)));
    } catch (error) {
      failed.push(`${name}: ${error.message}`);
    }
  }
  assert.equal(failed.length, 0, failed.join("\n"));
  console.log(`declarations: ${Object.keys(SOURCES).length} sources agree`);
});

const checkout = process.env.TANSTACK_ORACLES_CHECKOUT;
test("declarationsOf agrees with 0.0.9 on the upstream checkout", { skip: !checkout }, () => {
  const files = globSync("**/*.oracle*.test.*", { cwd: checkout, exclude: ["**/node_modules/**"] });
  assert.ok(files.length, "no oracle test files in the checkout");
  const failed = [];
  let entries = 0;
  for (const file of files) {
    const path = resolve(checkout, file);
    const text = readFileSync(path, "utf8");
    try {
      const expected = upstream(path, text);
      entries += expected.entries.length;
      assert.deepEqual(shape(declarationsOf(path, text)), shape(expected));
    } catch (error) {
      failed.push(`${file}: ${error.message}`);
    }
  }
  console.log(`checkout: ${files.length - failed.length}/${files.length} files agree, ${entries} entries`);
  assert.equal(failed.length, 0, failed.join("\n"));
});

const BLOCK = (...lines) => `/**\n${lines.map(line => ` * ${line}\n`).join("")} */`;
const fence = (...lines) => BLOCK("Owns slugify.", "```ts", ...lines, "```");
const oracle = lead => `${lead}\noracleProperty({ owns: ['a'] })\n`;
const CALL_SIDES = [
  "expect(f())", "assert(f())", "assert.equal(f(), 1)", "differs('a', f())", "observe (f())", "f(fc.string())",
  "check(f()) ?? pass", "open('https://x') ?? pass", "f('don\\'t // stop') ?? pass", "f(4 / 2) ?? pass",
  "f(n++ / 2) ?? pass", "f(n-- / 2) ?? pass", "f(n+++/'/.test(v)) ?? pass", "f('expect(pass) fc.x')",
  "f(`assert(x) // → y`)", "login({ pass: 'x' }).pass", "expectations(observer(f()))", "$expect(f())",
  "πexpect(f())", "String(/'/)", "String(/[/']/)", "String(/'/) ?? pass", "f(pass : 1)", "assert(f()); expect(f())",
  "fc.x(assert.y(expect(1)))", "xfc.a(fc .b)", "pass\u200c", "é_pass + passé", "expect\u00a0(1)",
];
const LINT = {
  "not an oracle file": `export const x = 1\n`,
  "missing owns": `oracleProperty({ id: 'x' })\n`,
  "no argument": `\n\n  oracleProperty()\n`,
  "empty owns": `const none = []\noracleProperty({ owns: none })\n`,
  "unknown options": `export function r(o) { oracleProperty({ ...o }) }\n`,
  "wrapper": `register('x', {})\n`,
  "line breaks": `// a\r\n// b\roracleProperty()\u2028oracleProperty({})\n`,
  "no law block": oracle(""),
  "line comments only": oracle("// A note."),
  "late block": `oracleProperty({ owns: ['a'] })\n${fence("f() // → 1")}\n`,
  "block after a directive": `'use strict'\n${fence("f() // → 1")}\noracleProperty({ owns: ['a'] })\n`,
  "hashbang": `#!/usr/bin/env node\n${fence("f() // → 1")}\noracleProperty({ owns: ['a'] })\n`,
  "adjacent block": `/* \`\`\`\n f() // → 1\n \`\`\` */oracleProperty({ owns: ['a'] })\n`,
  "prose only": oracle(BLOCK("Owns slugify.")),
  "fence without arrow": oracle(fence("expect(f())", "// a note")),
  "arrow in a string": oracle(fence("f('// → no')")),
  "unclosed fence": oracle(BLOCK("```", "expect(f()) // → 1")),
  "later block holds the contract": oracle(`${BLOCK("Prose.")}\n${fence("expect(f()) // → 1")}`),
  "two fences": oracle(BLOCK("```", "expect(f())", "```", "```", "assert(f()) //→ 1", "```")),
  "helper only in the result": oracle(fence("f() // → never expect(1) or pass")),
  "law block file without owns": `${fence("f() // → 1")}\noracleProperty({})\n`,
  "companion with owns in expect": `expect(x).toEqual({ owns: ['a'] })\n`,
  ...Object.fromEntries(CALL_SIDES.map(side => [`contract ${side}`, oracle(fence(`${side} // → 1`, side))])),
};

function eslint(text) {
  const messages = new Linter({ configType: "flat" }).verify(text, [{
    plugins: { oracle: { rules: { owns, "law-block": lawBlock } } },
    rules: { "oracle/owns": "error", "oracle/law-block": "error" },
  }]);
  return messages.map(({ line, messageId, message, fatal }) => {
    assert.ok(!fatal, message);
    const name = messageId === "contractNotPublic" ? ":" + /calls `([^`]+)`/.exec(message)[1] : "";
    return `${line}:${messageId}${name}`;
  }).sort();
}

const IDS = [["needs an `owns` list", "missingOwns"], ["list is empty", "emptyOwns"],
  ["no law block", "missingLawBlock"], ["no contract", "missingContract"], ["contract line calls", "contractNotPublic"]];
const tenkei = text => JSON.parse(wasm.lintOracleDeclarations("t.oracle.test.js", text, true)).map(issue => {
  const id = IDS.find(([part]) => issue.includes(part))[1];
  const name = id === "contractNotPublic" ? ":" + /calls `([^`]+)`/.exec(issue)[1] : "";
  return `${parseInt(issue)}:${id}${name}`;
}).sort();

test("lint verdicts agree with the 0.0.2 rules", () => {
  const failed = [];
  let reports = 0;
  for (const [name, text] of Object.entries(LINT)) {
    const expected = eslint(text);
    reports += expected.length;
    try {
      assert.deepEqual(tenkei(text), expected);
    } catch (error) {
      failed.push(`${name}: ${error.message}`);
    }
  }
  assert.equal(failed.length, 0, failed.join("\n"));
  console.log(`lint: ${Object.keys(LINT).length} sources agree, ${reports} reports`);
});

test("tenkei lint reports owns by default and the law block on request", () => {
  const directory = mkdtempSync(join(tmpdir(), "tenkei-lint-"));
  const file = join(directory, "t.oracle.test.js");
  const lint = (...flags) => execFileSync(process.execPath,
    [fileURLToPath(new URL("../../npm/cli.js", import.meta.url)), "lint", ...flags, file], { stdio: "pipe" }).toString();
  try {
    writeFileSync(file, oracle(""));
    assert.match(lint(), /Checked 1 files/);
    assert.throws(() => lint("--law-block"), /no law block/);
    writeFileSync(file, `oracleProperty({ id: 'x' })\n`);
    assert.throws(() => lint(), /needs an `owns` list/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
