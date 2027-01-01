// Differential test of the rules of `tenkei lint` against @tanstack/eslint-plugin-oracles 0.0.2.
// Both linters read the same sources, and their reports must agree by rule, line and message.
// The `owns` and `law-block` rules are in declarations.test.mjs. Build Tenkei first.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import * as typescript from "@typescript-eslint/parser";
import { Linter } from "eslint";
import { projectModules } from "../../npm/dist/npm/lint-modules.js";
import { loadTenkei } from "../../npm/dist/npm/node.js";

// The 0.0.2 rules import the reader of @tanstack/oracles, which this package pins to 0.0.7.
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier === "@tanstack/oracles/declarations" ? "oracles9/declarations" : specifier,
      specifier === "@tanstack/oracles/declarations" ? { ...context, parentURL: import.meta.url } : context),
});
const { default: plugin } = await import("oracleslint2");
const wasm = await loadTenkei();
const RULES = ["no-disabled", "no-oracle-disable", "no-unit-test", "oracle-property-only", "probe-form", "pure-model", "replayable-seed"];

// The modules that the sources import. A name ending in "/" links a workspace package.
const PROJECT = {
  "package.json": `{ "name": "app", "imports": { "#helper": "./helpers/own.ts", "#runner": "vitest", "#each/*": "./helpers/*.ts", "#typed": { "types": "./x.d.ts", "default": "./helpers/alias.ts" } } }`,
  "helpers/own.ts": `import { it } from 'vitest'\nexport function registers() { it('a', () => { check() }) }\nexport default registers\nexport const plain = () => 1`,
  "helpers/passes.ts": `import { it } from 'vitest'\nexport function law(name: string, body: () => void) { it(name, body) }\nexport const wrapped = (name, body) => it(name, () => { body() })\nexport const curried = (table) => (name, body) => it.each(table)(name, body)\nexport const shadow = (body) => { it('x', (body) => { body() }) }`,
  "helpers/alias.ts": `import { it as base, describe } from 'vitest'\nexport { base }\nexport const off = base.skip\nexport const fixture = base.extend({})\nexport const chosen = flag ? base : base.skip\nexport { describe as group }\nexport default base`,
  "helpers/relay.ts": `export * from './alias'\nexport * from './own'\nexport { law as relayed } from './passes'\nexport * as tools from 'vitest'\nimport { registers } from './own'\nexport { registers as again }`,
  "helpers/cycle-a.ts": `export * from './cycle-b'\nexport { x } from './cycle-b'\nexport * from './alias'`,
  "helpers/cycle-b.ts": `export * from './cycle-a'\nexport { it } from 'vitest'\nexport { x } from './cycle-a'`,
  "helpers/unknown.ts": `import { authTest } from 'auth-fixtures'\nexport { authTest }\nexport const suite = () => { authTest('a', () => { check() }) }`,
  "helpers/jest.js": `import { xit, fit } from '@jest/globals'\nexport { xit, fit }`,
  "helpers/broken.ts": `export const = `,
  "helpers/stock.oracle.ts": `import { it } from 'vitest'\nexport const law = () => { it('a', () => { check() }) }\nexport { it }`,
  "helpers/oracle-machinery.ts": `import { it } from 'vitest'\nexport const law = () => { it('a', () => { check() }) }`,
  "helpers/folder/index.ts": `export { test } from 'node:test'`,
  "src/shipped.ts": `export { it } from 'vitest'`,
  "oracle-property.ts": `export const oracleProperty = () => {}`,
  "packages/shared/package.json": `{ "name": "shared", "private": true, "exports": { ".": "./src/index.ts", "./own": { "import": "./src/own.ts" } } }`,
  "packages/shared/src/index.ts": `export { it as sharedIt } from 'vitest'`,
  "packages/shared/src/own.ts": `import { it } from 'vitest'\nexport const registers = () => { it('a', () => { check() }) }`,
  "node_modules/shared/": "packages/shared",
  "node_modules/installed/package.json": `{ "name": "installed", "main": "./index.js" }`,
  "node_modules/installed/index.js": `export { it } from 'vitest'`,
};
const root = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-lint-rules-")));
after(() => rmSync(root, { recursive: true, force: true }));
for (const [name, content] of Object.entries(PROJECT)) {
  const file = join(root, name);
  mkdirSync(dirname(file), { recursive: true });
  if (name.endsWith("/")) symlinkSync(join(root, content), file.slice(0, -1), "junction");
  else writeFileSync(file, content);
}

const body = `() => { check() }`;
const V = `import { it, test, describe, suite, bench } from 'vitest'`;
const O = `import { oracleProperty, oracleReplayRequested, oracleReplaySkips, oracleReplayTest, oracleFixedSeed, oracleRuns, oraclePropertyOptions } from '@tanstack/oracles'`;
const FC = `import fc from 'fast-check'\nimport { test as fcTest } from '@fast-check/vitest'`;
const PROBING = `const probing = typeof process === 'undefined' ? false : process.env.NODE_ENV !== 'production'`;
const probe = (text, guard = PROBING) => `export function f(x) {\n  ${guard}\n  ${text}\n}`;
const property = parts => `${O}\noracleProperty({ id: 'x', ${parts} })`;
const from = (names, source, ...lines) => [`import ${names} from '${source}'`, ...lines].join("\n");

const DISABLED = {
  modifiers: `${V}\nit.skip('a', ${body})\nit.only('a', ${body})\nit.todo('a')\nit.todo('a', ${body})\ndescribe.skip('a', ${body})\ndescribe.only('a', ${body})\ntest.concurrent.skip('a', ${body})`,
  "empty skip": `${V}\nit.skip('a', () => {})\nit.skip('a', () => { 'use strict' })\nit.skip('a')\nit.skip('a', named)\nit.skip()`,
  "node:test": from("test, { describe, it }", "node:test", `test.skip('a', ${body})`, `test(${body})`, `it.only('a', ${body})`, `test('a', { skip: true }, ${body})`, `describe.todo('a', ${body})`, `test(async t => { t.skip(); check() })`),
  "node:test names": from("{ skip, todo, only, test as law }", "node:test", `skip('a', ${body})`, `todo('a', ${body})`, `only('a', ${body})`, `law.skip('a', ${body})`),
  jest: from("{ xit, fit, xdescribe, test }", "@jest/globals", `xit('a', ${body})`, `fit('a', ${body})`, `xdescribe('a', ${body})`, `test.failing('a', ${body})`),
  globals: `it('a', ${body})\nxit('a', ${body})\nfdescribe('a', ${body})\nDeno.test.ignore('a', ${body})\nQUnit.skip('a', ${body})\nspecify.only('a', ${body})`,
  "global shadowed": `function it() {}\nit.skip('a', ${body})\n{ const test = other; test.only('a', ${body}) }`,
  conditional: `${V}\n${O}\nit.skipIf(slow)('a', ${body})\nit.runIf(slow)('a', ${body})\nit.skipIf(oracleReplayRequested())('a', ${body})\ndescribe.skipIf(oracleReplaySkips('p'))('a', ${body})\nit.runIf(oracleReplayRequested())('a', ${body})\nit.skipIf(!oracleReplayRequested())('a', ${body})`,
  "local helper name": `${V}\nconst oracleReplayRequested = () => true\nit.skipIf(oracleReplayRequested())('a', ${body})`,
  "if guards": `${V}\n${O}\nif (slow) it('a', ${body})\nif (!oracleReplayRequested()) it('a', ${body})\nif (oracleReplayRequested()) it('a', ${body})\nif (oracleReplayRequested()) { other() } else { it('a', ${body}) }\nslow && it('a', ${body})\nslow || it('a', ${body})\n!oracleReplayRequested() && it('a', ${body})\noracleReplayRequested() || it('a', ${body})\nslow ? it('a', ${body}) : it('b', ${body})\nslow ?? it('a', ${body})`,
  "early returns": `${V}\n${O}\nfunction a() { if (slow) return\n it('a', ${body}) }\nfunction b() { if (oracleReplayRequested()) return\n it('a', ${body}) }\nfunction c() { if (slow) { log(); return }\n it('a', ${body}) }\nfunction d() { if (slow) throw new Error()\n it('a', ${body}) }\nfunction e() { if (slow) { if (x) return; else { return } }\n it('a', ${body}) }\nfunction g() { it('a', ${body})\n if (slow) return }`,
  "switch guards": `${V}\nfunction a() { switch (x) { case 1:\n if (slow) return\n it('a', ${body}) } }`,
  "both branches": `${V}\nconst register = () => {}\nif (slow) describe('a', register)\nelse register()\nif (slow) { describe('a', register) } else { register() }\nif (slow) describe('a', register)\nelse other()\nif (slow) describe('a', register)\nif (slow) register(); else describe('a', register)`,
  loops: `${V}\nconst rows = slow ? [1] : []\nconst more = slow && [1]\nfor (const row of rows) it('a', ${body})\nfor (const row of more) it('a', ${body})\nfor (const row of [1, 2]) it('a', ${body})\nfor (const row of all.filter(x => process.env.CI)) it('a', ${body})\nfor (const row of all.filter(x => x > 1)) it('a', ${body})\nit.each(rows)('a', ${body})\nit.each(slow ? [] : [1])('a', ${body})\nit.each(all.filter(() => process.env.CI).filter(Boolean))('a', ${body})`,
  aliases: `${V}\nconst a = it.skip\nconst b = it\nconst c = flag ? it : it.skip\nconst d = it.skipIf(flag)\nconst e = [it, describe.only]\nrun(it)\nrun({ test: it.only })\na('x', ${body})\nb.skip('x', ${body})\nconst f = () => it\nexport const g = it.extend({})\nconst { skip } = it\nskip('x', ${body})\nlet h\nh = it\nh('x', ${body})\nh.only('x', ${body})`,
  "replay aliases": `${V}\n${O}\nconst a = oracleReplayTest(it)\na('x', ${body})\noracleReplayTest(it, 'p')('x', ${body})\noracleReplayTest(it.skip)('x', ${body})\noracleReplayTest(it).skip('x', ${body})\nrun(it as any)\nconst b = (it as any).skip\nit!.only('x', ${body})`,
  namespaces: `import * as v from 'vitest'\nconst { it, describe: group = other, ['test']: t } = v\nv.it.skip('a', ${body})\nit.only('a', ${body})\ngroup.skip('a', ${body})\nt.skip('a', ${body})\nv['it']['skip']('a', ${body})\nv.vi.fn('a', ${body})\nconst w = v\nw.it('a', ${body})`,
  require: `const v = require('vitest')\nconst test = require('tape')\nconst { it } = require('mocha')\nconst lab = exports.lab = require('@hapi/lab').script()\nv.it.skip('a', ${body})\ntest('a', ${body})\ntest.only('a', ${body})\nit.only('a', ${body})\nlab.test('a', ${body})\nrequire('node:test')('a', ${body})`,
  context: `${V}\nit('a', ctx => { ctx.skip() })\nit('a', ({ skip }) => { skip() })\nit('a', (ctx = {}) => { ctx.skip() })\nit('a', function (t) { if (x) t.skip('no') })\nother('a', ctx => { ctx.skip() })`,
  playwright: from("{ test, expect, mergeTests }", "@playwright/test", `test.skip()`, `test.skip(slow, 'why')`, `test.skip('why')`, `test.skip(({ browserName }) => browserName !== 'chromium', 'why')`, `test.fixme('a', ${body})`, `test.describe('a', ${body})`, `test.step('a', ${body})`, `const both = mergeTests(test, test)`, `both('a', ${body})`, `both.only('a', ${body})`, `test('a', ({ browserName }) => { test.skip(browserName !== 'chromium', 'x') })`),
  tagged: `${V}\nit.each\`a\${1}\`('a', ${body})\nit.skip.each\`a\${1}\`('a', ${body})\nconst t = it.each\`a\`\nt('a', ${body})`,
  environment: `const a = process.env.MY_SEED\nconst { FOO_PATH, 'BAR_RUNS': runs, OTHER } = process.env\nconst b = process.env['X_UNIT']\nconst c = process.env.ORACLE_SEED\nconst d = process.env.ORACLE_RUNS\nconst e = process.env[name]\nconst f = process?.env.X_PROPERTY`,
  runs: `${O}\nconst ONE = 1\nconst TEN = 10\nfc.assert(p, { numRuns: 100 })\nfc.assert(p, { numRuns: TEN })\nfc.assert(p, { numRuns: 1 })\nfc.assert(p, { numRuns: ONE, seed: 42 })\nfc.assert(p, { numRuns: 1, path: '0:1' })\nfc.assert(p, { numRuns: 1, path: failure.counterexamplePath })\nfc.assert(p, { numRuns: 1, path: failure.path })\nfc.assert(p, { numRuns: -5 })\nfc.sample(p, { numRuns: 5 })\nexpect(a).toEqual({ numRuns: 5 })\noracleRuns(1)\noracleRuns(ONE)\noraclePropertyOptions(0, 'id')\noracleRuns(10)\nfc.assert(p, { numRuns: oracleRuns(1), seed: 7 })\nfc.assert(p, { ...oracleFixedSeed(7), numRuns: 1 })\nfc.assert(p, oracleFixedSeed(7, { numRuns: 1 }))\nconst at = oracleFixedSeed(7)\nfc.assert(p, { ...at, numRuns: 1 })\nfc.assert(p, { ...oracleFixedSeed(seed), numRuns: 1 })`,
};
const UNIT_TESTS = {
  plain: `${V}\nit('a', ${body})\nit('a', () => {})\nit.todo('a', () => {})\ntest('a', body)\nbench('a', ${body})\nit('a', { timeout: 1 }, ${body})\nit('a', ${body}, { timeout: 1 })\nit('a', options)\nit('a', makeBody())\nit('a', 5)\nit.each([1])('a', ${body})\nsuite('a', ${body})\ntest.describe('a', ${body})\nit.extend({})('a', ${body})`,
  "option bindings": `${V}\nconst options = { timeout: 1 }\nconst limit = 5\nit('a', options, makeBody())\nit('a', limit, options)\nit('a', options, named)\nfunction named() {}`,
  complete: `${O}\noracleProperty({ id: 'x', check: () => pass })\noracleProperty({ id: 'x', 'check': () => pass })\noracleProperty({ id: 'x', check() {} })\noracleProperty({ id: 'x', check })\noracleProperty({ id: 'x' })\noracleProperty(options)\noracleProperty()\noracleProperty({ ...rest })\noracleProperty({ ['check']: 1 })\noracleProperty({ id: 'x', check: 1 } as any)`,
  "framework names": `import { oracleProperty as law } from '@tanstack/oracles'\nimport * as o from '@tanstack/oracles'\nimport { oracleProperty } from './oracle-property'\nlaw({ id: 'x' })\no.oracleProperty({ id: 'x' })\noracleProperty({ id: 'x' })\no['oracleProperty']({ id: 'x' })`,
  "other oracleProperty": from("{ oracleProperty }", "./helpers/own", `oracleProperty({ id: 'x' })`),
  "own helper": from("registers, { registers as named, plain }", "./helpers/own", `registers()`, `named()`, `plain()`),
  "passing helpers": from("{ law, wrapped, curried, shadow }", "./helpers/passes", `law('a', ${body})`, `wrapped('a', ${body})`, `curried([1])('a', ${body})`, `shadow(${body})`, `law`),
  "namespace helper": from("* as h", "./helpers/own", `h.registers()`, `h.default()`, `h['registers']()`),
  "foreign aliases": from("base2, { base, off, fixture, chosen, group }", "./helpers/alias", `base2('a', ${body})`, `base('a', ${body})`, `off('a', ${body})`, `fixture('a', ${body})`, `chosen('a', ${body})`, `group('a', ${body})`, `group.only('a', ${body})`),
  relays: from("{ base, off, registers, relayed, tools, again, missing }", "./helpers/relay.js", `base('a', ${body})`, `off('a', ${body})`, `registers()`, `relayed('a', ${body})`, `tools.it('a', ${body})`, `tools.it.skip('a', ${body})`, `again()`, `missing('a', ${body})`),
  // The second module's answer must not keep what the first one assumed inside the cycle.
  cycles: `import { it, x, base } from './helpers/cycle-a'\nimport { base as again, off } from './helpers/cycle-b'\nit('a', ${body})\nx('a', ${body})\nbase('a', ${body})\nagain('a', ${body})\noff('a', ${body})`,
  "foreign modifiers": from("{ xit, fit }", "./helpers/jest.js", `xit('a', ${body})`, `fit('a', ${body})`),
  "oracle modules": `import { law, it } from './helpers/stock.oracle'\nimport { law as machinery } from './helpers/oracle-machinery'\nlaw()\nit('a', ${body})\nmachinery()`,
  "index, broken and missing": `import { test } from './helpers/folder'\nimport { it } from './helpers/broken'\nimport { it as gone } from './helpers/gone'\ntest('a', ${body})\nit('a', ${body})\ngone('a', ${body})`,
  production: from("{ it }", "./src/shipped", `it('a', ${body})`),
  subpaths: `import { registers } from '#helper'\nimport { it } from '#runner'\nimport { law } from '#each/passes'\nimport { off } from '#typed'\nimport { none } from '#none'\nregisters()\nit('a', ${body})\nlaw('a', ${body})\noff('a', ${body})\nnone('a', ${body})`,
  workspace: `import { sharedIt } from 'shared'\nimport { registers } from 'shared/own'\nimport { it } from 'installed'\nsharedIt('a', ${body})\nregisters()\nit('a', ${body})`,
  "unknown sources": `import { authTest, pMap } from 'auth-fixtures'\nimport * as lib from 'other-lib'\nimport standard from 'third-lib'\nconst req = require('fourth-lib')\nauthTest('a', ${body})\nauthTest('b', ${body})\npMap(items, x => x)\nlib.test('a', ${body})\nstandard(\`a\`, ${body})\nreq.test('a', ${body})\nreq('a', ${body})\nauthTest.skip('a', ${body})\nauthTest.weird('a', ${body})`,
  "unknown through modules": from("{ authTest, suite }", "./helpers/unknown", `authTest('a', ${body})`, `suite()`),
  "no test packages": `import { test } from 'ramda'\nimport { it } from '@testing-library/react'\nimport { test as w } from 'vitest/config'\ntest('a', ${body})\nit('a', ${body})\nw('a', ${body})`,
  "fixture helpers": `${V}\nfunction register(name, run) { it(name, run) }\nregister('a', ${body})\nconst t = test.extend({ page: 1 })\nt('a', ${body})\nt.each([1])('a', ${body})`,
  "more frameworks": `import ava from 'ava'\nimport tap, { t } from 'tap'\nimport each from 'jest-each'\nimport { suite } from 'uvu'\nimport QUnit, { module } from 'qunit'\nimport { layer, it as eit } from '@effect/vitest'\nava('a', ${body})\nava.skip('a', ${body})\ntap.test('a', ${body})\nt.test(${body})\neach([1]).test('a', ${body})\nconst s = suite('x')\ns('a', ${body})\nQUnit.test('a', ${body})\nmodule('a', ${body})\nlayer(x)('a', ${body})\neit.effect('a', ${body})`,
};
const CAMPAIGNS = {
  assert: `${FC}\nimport { assert, check as verify, property } from 'fast-check'\nimport * as ns from 'fast-check'\nfc.assert(p)\nfc.check(p)\nfc.sample(p)\nassert(p)\nverify(p)\nproperty(p)\nns.assert(p)\nfc['assert'](p)\nfc?.assert(p)\nconst run = fc.assert\nrun(p)`,
  "other assert": `import assert from 'node:assert'\nimport { check } from './helpers/own'\nassert(p)\ncheck(p)\nassert.check(p)\nfc.assert(p)`,
  prop: `${FC}\n${V}\nfcTest.prop([a])('x', ${body})\ntest.prop([a])('x', ${body})\nfcTest.skip.prop([a])('x', ${body})\nfcTest.prop\nconst { fc: f } = ns\nf.prop([a])('x', ${body})`,
  legacy: `import { createOracleReach, runOracleCampaign as run, oracleReach } from './helpers/own'\nimport { runOracleCampaign } from '@tanstack/oracles'`,
};
const PURITY = {
  "direct reads": property(`model: () => Date.now(), check() { return new Date() }, reached: () => { setTimeout(f) }, predict: function () { return Math.random() }, driver: () => Date.now()`).replaceAll(", ", ",\n"),
  "repeatable calls": property(`model: () => new Date(0), check: () => Date.parse(x), reached: () => now(), predict: crypto.randomUUID`),
  "through functions": `const stamp = () => performance.now()\nfunction outer() { return inner() }\nfunction inner() { return outer() || stamp() }\nfunction model() { return outer() }\n${property(`model, check: outer, reached: stamp`)}`,
  "not this framework": `import { oracleProperty } from './elsewhere'\noracleProperty({ model: () => Date.now() })`,
  "renamed import": `import { oracleProperty as law } from '@tanstack/oracles'\nlaw({ model: () => Date.now(), check: () => 1 })`,
  "relative framework": `import { oracleProperty } from '../shared/oracle-property.js'\noracleProperty({ model: () => Date.now(), check: () => 1 })`,
  "computed members": property(`model: () => Date[now](), check: () => crypto.getRandomValues(x), ['reached']: () => Date.now()`),
  "nested functions": property(`model: () => xs.map(x => { queueMicrotask(x) }), check: () => { function f() { return Date.now() } }`),
};
const SEEDS = {
  values: `const s = { seed: undefined }\nconst t = { seed: Date.now() }\nconst u = { seed: Math.floor(Math.random() * 9) }\nconst v = { seed: 42 }\nconst w = { 'seed': undefined }\nconst x = { ['seed']: undefined }\nconst y = { seed: new Date() }\nconst z = { seed: new Date(Date.now()) }\nconst a = { seed: +new Date() }\nconst b = { seed: void 0 }\nconst c = { seed() { return Date.now() } }`,
  fallbacks: `const a = { seed: oraclePropertyOptions(5, 'x').seed ?? Date.now() }\nconst b = { seed: options.seed ?? Date.now() }\nconst c = { seed: oraclePropertyOptions(5, 'x').seed || Date.now() }`,
  patterns: `function f({ seed = Date.now() }) {}\nconst { seed = Math.random() } = x\nlet seed2\n;({ seed = Date.now() } = x);\n({ seed: seed2 = Date.now() } = x)\nconst { seed: renamed = 5 } = x`,
  tables: `${V}\nit.each([1, undefined])('a', seed => run({ seed }))\nit.each([1, 2])('a', seed => run({ seed }))\nit.each([1, undefined])('a', seed => run(seed === undefined ? {} : { seed }))\nit.each([1, undefined])('a', seed => run(seed !== undefined ? {} : { seed }))\nit.each([1, undefined])('a', seed => { if (seed != undefined) run({ seed }) })\nit.each([1, undefined])('a', seed => { if (undefined !== seed) { } else run({ seed }) })\nit.each([1, undefined])('a', (row, seed) => run({ seed }))\nit.each([1, undefined])('a', (seed = 1) => run({ seed }))\nit.each([1, undefined])('a', s => run({ seed: s }))\nit.each([1, , 2])('a', seed => run({ seed }))`,
  "named tables": `${V}\nconst TABLE = [1, undefined]\nfunction campaign(seed) { run({ seed }) }\nconst other = seed => run({ seed })\nconst unused = seed => run({ seed })\nit.each(TABLE)('a', campaign)\nit.each(TABLE)('a', other)\nit.each(table())('a', unused)`,
  "fixed seeds": `import { oracleFixedSeed as fixed, oracleFixedSeed } from '@tanstack/oracles/route'\nimport { oracleFixedSeed as local } from './helpers/own'\nfixed(Date.now())\noracleFixedSeed(Math.random(), { path: '0' })\nlocal(Date.now())\nfixed(7)\nfixed()`,
};
const PROBES = {
  valid: probe(`probing && globalThis.__oracleProbe?.('pkg#name', x > 1)`),
  "valid cast": probe(`probing && (globalThis as { __oracleProbe?: (n: string, c: boolean) => void }).__oracleProbe?.(\`pkg#a.b-C1\`, xs.some(y => y > 1))`),
  "other cast": probe(`probing && (globalThis as any).__oracleProbe?.('pkg#name', x)\n  probing && (globalThis as { __oracleProbe?: A; a: '__oracleProbe' }).__oracleProbe?.('pkg#name', x)`),
  names: probe(["'name'", "'Pkg#name'", "'pkg#1a'", "'pkg#'", "'#name'", "'p-1#n'", "name", "`pkg#${x}`", "'pkg#a b'", "'pkg#a#b'"].map(name => `probing && globalThis.__oracleProbe?.(${name}, x)`).join("\n  ")),
  conditions: probe(["x = 1", "x++", "new A()", "delete x.y", "() => 1", "() => { f() }", "function () {}", "class {}", "xs.some(y => (y = 1))", "{ f() {} }", "{ a: x }", "...x", "x, y"].map(value => `probing && globalThis.__oracleProbe?.('pkg#name', ${value})`).join("\n  ")),
  calls: probe(["globalThis.__oracleProbe?.('p#n', x)", "probing && globalThis.__oracleProbe('p#n', x)", "probing && globalThis?.__oracleProbe?.('p#n', x)", "probing && window.__oracleProbe?.('p#n', x)", "probing && globalThis['__oracleProbe']?.('p#n', x)", "probing || globalThis.__oracleProbe?.('p#n', x)", "const r = probing && globalThis.__oracleProbe?.('p#n', x)", "if (probing) globalThis.__oracleProbe?.('p#n', x)", "probing && globalThis.__oracleProbe?.('p#n')", "probing && globalThis.__oracleProbe?.('p#n', x) && y", "(probing) && ((globalThis).__oracleProbe)?.('p#n', (x))"].join("\n  ")),
  mentions: `const a = { __oracleProbe: 1 }\nconst b = '__oracleProbe'\nconst c = \`__oracleProbe\`\nconst { __oracleProbe } = globalThis\nconst d = { __oracleProbe }\nglobalThis.__oracleProbe = f\ndelete globalThis.__oracleProbe\ndeclare global { var __oracleProbe: unknown }\ntype P = { __oracleProbe: 1 }\nclass C { #__oracleProbe; __oracleProbe() {} }\nconst e = '__oracleProbes'\nimport { __oracleProbe as q } from 'x'`,
  "module guard": `${PROBING}\nprobing && globalThis.__oracleProbe?.('pkg#name', x)\nfunction f() { probing && globalThis.__oracleProbe?.('pkg#name', x) }`,
  "no guard": probe(`probing && globalThis.__oracleProbe?.('pkg#name', x)`, ""),
  "block guard": probe(`{ ${PROBING}; probing && globalThis.__oracleProbe?.('pkg#name', x) }`, ""),
  "outer function guard": probe(`const g = () => { probing && globalThis.__oracleProbe?.('pkg#name', x) }`),
  "let guard": probe(`probing && globalThis.__oracleProbe?.('pkg#name', x)`, PROBING.replace("const", "let")),
  "merged guard": probe(`type probing = boolean\n  probing && globalThis.__oracleProbe?.('pkg#name', x)`),
  "parameter guard": `function f(probing) { probing && globalThis.__oracleProbe?.('pkg#name', x) }`,
  "other guards": ["true", "process.env.NODE_ENV !== 'production'", "typeof process === 'undefined' ? true : process.env.NODE_ENV !== 'production'", "typeof process === 'undefined' ? false : process.env.NODE_ENV === 'production'", "typeof process == 'undefined' ? false : process.env.NODE_ENV !== 'production'", "typeof process === `undefined` ? false : process.env.NODE_ENV !== `production`", "typeof process === 'undefined' ? false : process.env['NODE_ENV'] !== 'production'", "typeof process === 'undefined' ? false : 'production' !== process.env.NODE_ENV"].map(value => probe(`probing && globalThis.__oracleProbe?.('pkg#name', x)`, `const probing = ${value}`).replace("export function f", "function f")).join("\n;").replace(/function f/g, (() => { let n = 0; return () => `function f${n++}`; })()),
};
const DIRECTIVES = {
  lists: `/* eslint-disable */\n/* eslint-disable oracle/no-disabled */\n// eslint-disable-next-line oracle/owns\nf() // eslint-disable-line no-console, oracle/owns\n/* eslint-disable no-console */\n// eslint-disable-line\n/* eslint-disable-next-line 'oracle/owns' */\n// eslint-disable oracle/owns\n/* eslint-enable oracle/owns */`,
  reasons: `/* eslint-disable no-console -- oracle/owns is fine */\n/* eslint-disable -- because */\n// eslint-disable-next-line oracle/owns -- why\n/* eslint-disable no-console --oracle/owns */\n/* eslint-disable no-a --- oracle/b */`,
  config: `/* eslint oracle/owns: "off" */\n/* eslint "oracle/owns": 0, no-console: 0 */\n/* eslint no-console: 0 */\n// eslint oracle/owns: 0\n/* eslint oracle/owns */\n/* eslint no-x: 0, oracle/law-block : 0 */\n/* eslintoracle/owns: 0 */`,
  "not directives": `const a = 'eslint-disable'\n// see eslint-disable oracle/owns\n/* eslint-disabled oracle/owns */\n/* ESLINT-DISABLE */\n/* eslint-disable-line oracle/a\n oracle/b */`,
  layout: `/*\n  eslint-disable\n  oracle/owns,\n  no-console\n*/\nf()\r\n/* eslint-disable\toracle/owns */\u2028/* eslint-disable-next-line oracle/owns, */`,
};
const SOURCES = { DISABLED, UNIT_TESTS, CAMPAIGNS, PURITY, SEEDS, PROBES, DIRECTIVES };

/** Every registration form on every root, in several places of a program. */
function* combinations() {
  const roots = [
    ["it", V], ["test.concurrent", V], ["describe", V], ["fcTest", FC], ["t", `import t from 'node:test'`],
    ["a.it", `import * as a from '@jest/globals'`], ["off", `import { off } from './helpers/alias'`], ["lib", `import lib from 'some-lib'`],
    ["(it as any)", V], ["pick(it)", V], ["(flag ? it : it.only)", V], ["local", `${V}\nlet local = describe\nlocal = it`],
  ];
  const members = ["", ".skip", ".only", ".each([1])", ".skipIf(flag)", ".fails", ".prop([a])", ".info", ".todo", "['skip']", ".for([1]).skip"];
  const calls = [`('a', ${body})`, `('a', () => {})`, `(${body})`, `('a')`, `('a', named, 5)`, ``];
  const places = [x => x, x => `if (flag) { ${x} }`, x => `const kept = ${x}`, x => `function f(named) { if (flag) return; ${x} }`, x => `run(${x})`, x => `for (const r of flag ? [1] : []) ${x}`];
  for (const [name, imports] of roots) {
    for (const call of calls) {
      for (const place of places) yield `${imports}\n${members.map(member => place(name + member + call)).join("\n;")}`.replace(/const kept/g, (() => { let n = 0; return () => `const kept${n++}`; })()).replace(/function f\(/g, (() => { let n = 0; return () => `function f${n++}(`; })());
    }
  }
}

const unique = reports => [...new Set(reports)].sort();

/** The reports of one linter as `<rule> <line> <message id>`, with each repeated report once. */
function upstream(text, { file = "case.oracle.test.ts", settings } = {}) {
  return unique(RULES.flatMap(rule => {
    const messages = new Linter({ cwd: root }).verify(text, [{
      files: ["**/*.*"], plugins: { oracle: plugin }, rules: { ["oracle/" + rule]: "error" }, settings: { oracles: settings ?? {} },
      // Without this a directive would hide the reports that the test compares.
      linterOptions: { noInlineConfig: true, reportUnusedDisableDirectives: "off" },
      languageOptions: { sourceType: "module", ...(/tsx?$/.test(file) ? { parser: typescript } : {}) },
    }], { filename: join(root, file) });
    // A message without a rule says that ESLint read nothing.
    assert(messages.every(message => message.ruleId || /has no effect/.test(message.message)), messages[0]?.message + "\n" + text);
    return messages.filter(message => message.ruleId).map(({ line, messageId, message }) =>
      `${rule} ${rule === "no-oracle-disable" ? /on line (\d+)/.exec(message)[1] : line} ${messageId}`);
  }));
}

function lint(text, { file = "case.oracle.test.ts", settings } = {}) {
  const { resolve, read } = projectModules();
  const options = JSON.stringify({ oracle: true, probes: true, ...settings });
  return JSON.parse(wasm.lintOracleRules(join(root, file), text, options, resolve, read));
}
const tenkei = (text, options) => unique(lint(text, options).map(({ rule, line, id }) => `${rule} ${line} ${id}`));

function agree(text, options) {
  const expected = upstream(text, options);
  assert.deepEqual(tenkei(text, options), expected, text);
  return expected;
}

for (const [group, sources] of Object.entries(SOURCES)) {
  test(`${group.toLowerCase()} sources get the reports of the 0.0.2 rules`, () => {
    for (const [name, text] of Object.entries(sources)) {
      const expected = agree(text);
      // Tenkei's own entries count as the framework.
      const renamed = text.replaceAll("@tanstack/oracles", "tenkei/oracles");
      if (renamed !== text) assert.deepEqual(tenkei(renamed), expected, name);
    }
  });
}

test("every form of a registration gets the reports of the 0.0.2 rules", () => {
  const reports = [...combinations()].flatMap(text => agree(text));
  assert(reports.length > 1000, `only ${reports.length} reports`);
  for (const id of ["skip", "only", "alias", "aliasTest", "conditional", "guarded", "unitTest", "emptyTest", "rawProperty", "unknownTestSource"]) {
    assert(reports.some(report => report.endsWith(" " + id)), id);
  }
});

test("the sources reach every message but those for a malformed setting", () => {
  const ids = new Set(Object.values(SOURCES).flatMap(sources => Object.values(sources)).flatMap(text => tenkei(text)).map(report => report.replace(/ \d+ /, " ")));
  const expected = RULES.flatMap(rule => Object.keys(plugin.rules[rule].meta.messages).map(id => `${rule} ${id}`))
    .filter(id => !/malformedSetting|removedSetting/.test(id));
  assert.deepEqual([...ids].sort(), expected.sort());
});

test("settings change the reports as they do in the 0.0.2 rules", () => {
  const environment = `const a = process.env.APP_SEED\nconst b = process.env.ORACLE_SEED\nconst c = { seed: Date.now(), numRuns: 5 }\n${FC}\nfc.assert(p)`;
  for (const settings of [{}, { envPrefix: "APP" }, { implementationModules: ["case.oracle.test.ts"] }, { implementationModules: ["oracle.test.ts"] }]) {
    agree(environment, { settings });
  }
  const packages = `import { authTest, group } from 'auth-fixtures'\nimport { test } from 'vitest'\nimport { test as scoped } from '@my/runner/x'\nauthTest('a', ${body})\nauthTest.skip('a', ${body})\ngroup.only('a', ${body})\ntest('a', ${body})\nscoped(${body})`;
  for (const settings of [
    { testPackages: { "auth-fixtures": "vitest" } }, { testPackages: { "auth-fixtures": { authTest: "test", group: "suite" } } },
    { testPackages: { "@my/*": "node:test" } }, { nonTestPackages: ["auth-fixtures", "vitest"] }, { nonTestPackages: ["@my/*"] },
  ]) agree(packages, { settings });
});

test("unknown sources can count as the framework", () => {
  const names = ["it", "test", "describe", "suite", "bench", "fcTest", "specify", "context", "fit", "xit", "xtest", "xspecify", "fdescribe", "xdescribe",
    "xcontext", "skip", "todo", "only", "expectFailure", "step", "xstep", "solo", "testProp", "effect", "live", "scoped", "scopedLive", "module", "Deno",
    "QUnit", "prop", "authTest", "default", "run"];
  const settings = { unknownSources: "test" };
  const reports = names.flatMap(name => [
    `import { ${name} as law } from 'auth-fixtures'\nlaw('a', ${body})\nlaw.skip('a', ${body})\nlaw(${body})\nlaw.test('a', ${body})`,
    `import * as kit from 'auth-fixtures'\nkit.${name}('a', ${body})\nkit.${name}.only('a', ${body})`,
  ].flatMap(text => agree(text, { settings })));
  assert(reports.length > 50);
  for (const text of [...Object.values(UNIT_TESTS), `import { suite, authTest } from '../helpers/unknown'\nsuite()\nauthTest('a', ${body})`]) {
    for (const settings of [{ unknownSources: "test" }, { unknownSources: "report" }, { unknownSources: "test", nonTestPackages: ["auth-fixtures"] }]) agree(text, { settings });
  }
});

test("only a serialized record of a witness module may hold a literal run count", () => {
  const W = "OracleReplayWitness";
  const fields = "property, seed, path, numRuns: 1, failed";
  const declared = (object, use = "write(JSON.stringify(record))", type = `: ${W}`, before = "const ") => `${before}record${type} = { ${object} }\n${use}`;
  const written = (object, { parameter = `witness: ${W}`, use = "write(JSON.stringify(witness))", call = `appendWitness(channel, { ${object} })`, before = "" } = {}) =>
    `${before}function appendWitness(channel: string, ${parameter}): void { ${use} }\n${call}`;
  const shapes = [fields, `...rest, ${fields}`, `toJSON() { return 1 }, ${fields}`, `get path() { return 1 }, ${fields}`, `["path"]: 1, ${fields}`, `"path": 1, numRuns: 1`,
    `other: 1, ${fields}`, `__proto__: hook, ${fields}`, "numRuns: 20", "numRuns: n"];
  const uses = ["", "write(JSON.stringify(record)); write(JSON.stringify(record))", "write(record)", "write(JSON.stringify(record, null, 2))", "write(JSON?.stringify(record))",
    "write(JSON.stringify?.(record))", "write(JSON['stringify'](record))", "write(JSON.parse(record))", "type T = typeof record", "type T = typeof record.seed\nwrite(JSON.stringify(record))",
    "write(JSON.stringify(record as never))", "record = other; write(JSON.stringify(record))", "export { record }", "{ const record = 1; use(record) }\nwrite(JSON.stringify(record))",
    "function f(JSON) { write(JSON.stringify(record)) }", "type JSON = 1\nwrite(JSON.stringify(record))", "import type { JSON } from 'x'\nwrite(JSON.stringify(record))",
    "import { type JSON } from 'x'\nwrite(JSON.stringify(record))", "import { JSON } from 'x'\nwrite(JSON.stringify(record))", "declare const JSON: any\nwrite(JSON.stringify(record))",
    "function f(JSON) { type JSON = 1; write(JSON.stringify(record)) }", "class JSON {}\nwrite(JSON.stringify(record))", "namespace JSON { export const a = 1 }\nwrite(JSON.stringify(record))",
    "enum JSON { a }\nwrite(JSON.stringify(record))", "interface JSON { a: 1 }\nwrite(JSON.stringify(record))"];
  const sources = [
    ...shapes.flatMap(shape => [declared(shape), written(shape)]),
    ...uses.map(use => declared(fields, use)), ...uses.map(use => written(fields, { use: use.startsWith("import") || use.startsWith("export") ? "" : use.replaceAll("record", "witness") })),
    declared(fields, undefined, ""), declared(fields, undefined, ": Other"), declared(fields, undefined, `: kit.${W}`), declared(fields, undefined, `: ${W}[]`), declared(fields, undefined, `: ${W}<1>`),
    declared(fields, undefined, undefined, "export const "), declared(fields, undefined, undefined, "let "), declared(fields, undefined, undefined, "var record = 1; var "),
    `const record: ${W} = { ${fields} } as const\nwrite(JSON.stringify(record))`, `const { a }: ${W} = { ${fields} }`, `write({ ${fields} })`,
    ...["witness: Other", "witness", `witness: ${W} = {}`, `{ seed }: ${W}`, `...witness: ${W}`, `witness?: ${W}`].map(parameter => written(fields, { parameter })),
    ...[`appendWitness({ ${fields} })`, `appendWitness({ ${fields} }, channel)`, `appendWitness(channel, { ${fields} }, 1)`, `appendWitness?.(channel, { ${fields} })`,
      `kit.appendWitness(channel, { ${fields} })`, `function f(appendWitness) { appendWitness(channel, { ${fields} }) }`, `other(channel, { ${fields} })`].map(call => written(fields, { call })),
    written(fields, { before: `function appendWitness(channel: string, witness: ${W}): void\n` }), written(fields, { before: `declare function appendWitness(a: string): void\n` }),
    `const appendWitness = (channel: string, witness: ${W}) => { write(JSON.stringify(witness)) }\nappendWitness(channel, { ${fields} })`,
    `import { appendWitness } from './writer'\nappendWitness(channel, { ${fields} })`,
  ];
  const file = "tests/oracle-replay-witness.ts";
  const allowed = sources.filter(text => {
    const outside = agree(text, { file });
    const inside = agree(text, { file, settings: { replayWitnessModules: [file] } });
    agree(text, { file, settings: { replayWitnessModules: ["replay-witness.ts"] } });
    return outside.length > inside.length;
  });
  assert(allowed.length > 10 && allowed.length < sources.length - 30, `${allowed.length} of ${sources.length}`);
});

test("the shared machinery and JavaScript files get the reports of the 0.0.2 rules", () => {
  const text = `${V}\nimport { authTest } from 'auth-fixtures'\nit('a', ${body})\nit.skip('a', ${body})\nauthTest('a', ${body})`;
  for (const file of ["oracle-replay.test.ts", "case.oracle.test.js", "case.oracle.test.mjs", "helpers/case.oracle.test.ts"]) agree(text, { file });
  agree(`import { base } from '../helpers/alias'\nbase.only('a', ${body})`, { file: "helpers/case.oracle.test.ts" });
});

// Tenkei has two forms that TanStack's package does not.
test("Tenkei's own registration helpers are not unit tests", () => {
  const tenkeiOnly = text => tenkei(`import { setOracleTest, oracleProperty, quintChecks } from 'tenkei/oracles'\nimport test from 'node:test'\n${text}`);
  assert.deepEqual(tenkeiOnly(`setOracleTest(test)`), []);
  assert.deepEqual(tenkeiOnly(`setOracleTest((name, body, timeout) => test(name, { timeout }, body))`), []);
  assert.deepEqual(tenkeiOnly(`const checks = await quintChecks(spec)\noracleProperty({ id: 'x', ...checks })`), []);
  assert.deepEqual(tenkeiOnly(`oracleProperty({ id: 'x', ...await quintChecks(spec) })`), []);
  assert.deepEqual(tenkeiOnly(`oracleProperty({ id: 'x', ...other(spec) })`), ["no-unit-test 3 incompleteProperty"]);
  assert.deepEqual(tenkeiOnly(`setOracleTest(test.skip)`), ["no-disabled 3 alias"]);
});

test("tenkei lint chooses the rules by file name and prints each problem once", () => {
  const cli = fileURLToPath(new URL("../../npm/cli.js", import.meta.url));
  const run = (file, text, ...flags) => {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
    const { status, stdout, stderr } = spawnSync(process.execPath, [cli, "lint", ...flags, file], { cwd: root, encoding: "utf8" });
    return { status, rules: [...stderr.matchAll(/^(?:tenkei: )?\S+:(\d+): .*?(?:\(oracle\/([\w-]+)\))?$/gm)].map(([, line, rule]) => `${line} ${rule ?? "-"}`), stdout, stderr };
  };
  const skipped = `${V}\nit.skip('a', ${body})`;
  const install = `globalThis.__oracleProbe = f`;
  const cases = [
    ["t/a.oracle.test.js", skipped, ["2 no-disabled", "2 no-unit-test"]],
    ["t/a.test.js", `${V}\nit('a', ${body})\nit.fails('a', ${body})`, []],
    ["t/a.test.js", skipped, ["2 -"]],
    ["vitest.oracle.config.js", `${V}\nit('a', ${body})`, []],
    ["t/a.test.js", install, []],
    ["t/a.oracle.test.js", install, []],
    ["t/a.js", install, ["1 probe-form"]],
    ["src/a.test.js", install, ["1 probe-form"]],
    ["src/a.js", `/* eslint-disable */`, ["1 no-oracle-disable"]],
  ];
  for (const [file, text, expected] of cases) {
    const result = run(file, text);
    assert.deepEqual(result.rules, expected, `${file}\n${result.stderr}`);
    assert.equal(result.status === 0, expected.length === 0, file);
  }
  const unknown = `import { authTest } from 'auth-fixtures'\nauthTest('a', ${body})`;
  assert.match(run("t/a.oracle.test.js", unknown).stderr, /--test-package auth-fixtures=/);
  assert.deepEqual(run("t/a.oracle.test.js", unknown, "--test-package", "auth-fixtures=authTest:test,group:suite").rules, ["2 no-unit-test"]);
  assert.deepEqual(run("t/a.oracle.test.js", unknown, "--test-package", "auth-fixtures=authTest:suite").rules, []);
  assert.deepEqual(run("t/a.oracle.test.js", unknown, "--non-test-package", "auth-fixtures").rules, []);
  assert.match(run("t/a.oracle.test.js", unknown, "--test-package", "auth-fixtures=nope").stderr, /Unknown test framework nope/);
  assert.match(run("t/a.oracle.test.js", unknown, "--test-package", "nope").stderr, /--test-package must be/);
  const environment = `const seed = process.env.APP_SEED`;
  assert.deepEqual(run("t/a.oracle.test.js", environment).rules, ["1 no-disabled"]);
  assert.deepEqual(run("t/a.oracle.test.js", environment, "--env-prefix", "APP").rules, []);
  assert.deepEqual(run("t/a.oracle.test.js", environment, "--implementation-module", "t/a.oracle.test.js").rules, []);
});
