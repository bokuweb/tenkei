import assert from "node:assert/strict";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { pathToFileURL } from "node:url";
import { withInstrumentedEsm, type EsmInstrumentationTarget } from "./esm-instrumentation.ts";

function fixture(context: TestContext) {
  const directory = mkdtempSync(join(tmpdir(), "tenkei-esm-"));
  context.after(() => rmSync(directory, { recursive: true, force: true }));
  function write(name: string, contents: string): string {
    const path = join(directory, name);
    writeFileSync(path, contents);
    return path;
  }
  function comparison(name: string, operator: string, prefix = ""): EsmInstrumentationTarget {
    const typed = name.endsWith(".mts") ? ": unknown" : "";
    const expression = `${prefix}export const check = (a${typed}, b${typed}) => a ${operator} b;\n`;
    return {
      path: write(name, expression),
      sites: [{ id: name, line: 1, column: expression.indexOf(` ${operator} `) + 2 }],
    };
  }
  return { comparison, write };
}

function startRuntime(mutate = true) {
  const declared: string[] = [];
  const choices: { site: string; original: boolean; replacement: boolean }[] = [];
  return {
    declared, choices,
    declare(site: string) {
      declared.push(site);
    },
    choose(site: string, original: boolean, replacement: boolean) {
      choices.push({ site, original, replacement });
      return mutate ? replacement : original;
    },
  };
}

const importFixture = (path: string) => import(pathToFileURL(path).href);

test("instruments selected ESM paths through a real dynamic import and leaves other modules alone", async (t) => {
  const { comparison, write } = fixture(t);
  const selected = comparison("selected.mts", "===", "\uFEFF");
  const unselected = comparison("unselected.mjs", "===");
  const commonjs = write("common.cjs", "exports.check = (a, b) => a === b;\n");
  const alias = join(dirname(selected.path), "alias.mts");
  symlinkSync(selected.path, alias);
  const bridge = write("bridge.mjs", 'export { check } from "./alias.mts";\n');
  const plain = await importFixture(selected.path);
  const runtime = startRuntime();

  const instrumented = await withInstrumentedEsm(runtime, [selected], async () => {
    const subject = await importFixture(bridge);
    assert.equal(subject.check(1, 1), false);
    assert.equal(plain.check(1, 1), true);
    assert.equal((await importFixture(unselected.path)).check(1, 1), true);
    assert.equal((await importFixture(commonjs)).check(1, 1), true);
    return subject;
  });

  assert.equal(instrumented.check(1, 1), true);
  assert.equal((await importFixture(selected.path)).check(1, 1), true);
  assert.deepEqual(runtime.declared, ["selected.mts"]);
  assert.deepEqual(runtime.choices, [{ site: "selected.mts", original: true, replacement: false }]);
});

test("uses the comparison operator's replacement while preserving coercion and exceptions", async (t) => {
  const { comparison } = fixture(t);
  const selected = ["!==", "<", "<=", ">", ">="].map((op, index) => comparison(`operator-${index}.mjs`, op));
  const runtime = startRuntime();

  await withInstrumentedEsm(runtime, selected, async () => {
    const [{ check: ne }, { check: lt }, { check: le }, { check: gt }, { check: ge }] = await Promise.all(
      selected.map(({ path }) => importFixture(path)),
    );
    assert.equal(ne(1, 1), true);
    assert.equal(lt("b", "b"), true);
    assert.equal(le("a", "a"), false);
    assert.equal(gt(1n, 1), true);
    assert.equal(ge(null, 0), false);
    assert.equal(lt(NaN, NaN), false);
    const effects: string[] = [];
    const left = { valueOf() { effects.push("left"); return 1; } };
    const right = { valueOf() { effects.push("right"); return 1; } };
    assert.equal(lt(left, right), false);
    assert.deepEqual(effects, ["left", "right"]);
    assert.throws(() => lt(Symbol(), 0), TypeError);
  });

  assert.deepEqual(runtime.choices.map(({ original, replacement }) => [original, replacement]), [
    [false, true], [false, true], [true, false], [false, true], [true, false], [false, false], [false, false],
  ]);
});

test("flips boolean literals and drops negation while preserving the raw operand and evaluation order", async (t) => {
  const { write } = fixture(t);
  const lines = [
    "export const negate = operand => !operand();",
    "export const choose = (guard, operand) => guard ? !operand() : false;",
    "export const literals = () => [true, false];",
  ];
  const path = write("pointwise.mjs", lines.join("\n"));
  const site = (id: string, line: number, token: string) => ({ id, line, column: lines[line - 1].indexOf(token) + 1 });
  const sites = [
    site("negate", 1, "!"), site("branched", 2, "!"), site("fallback", 2, "false"),
    site("true", 3, "true"), site("false", 3, "false"),
  ];
  const mutant = startRuntime();
  const clean = startRuntime(false);
  const operand = { valueOf() { throw new Error("negation must not coerce this operand"); } };
  let evaluations = 0;
  const get = () => (++evaluations, operand);
  const mutated = await withInstrumentedEsm(mutant, [{ path, sites }], async () => {
    const subject = await importFixture(path);
    assert.equal(subject.negate(get), operand);
    assert.equal(subject.negate(() => 0), 0);
    assert.equal(subject.choose(false, () => assert.fail("lazy branch was evaluated")), true);
    assert.equal(subject.choose(true, get), operand);
    assert.deepEqual(subject.literals(), [false, true]);
    assert.equal(evaluations, 2);
    return subject;
  });
  await withInstrumentedEsm(clean, [{ path, sites }], async () => {
    const subject = await importFixture(path);
    assert.equal(subject.negate(get), false);
    assert.equal(subject.negate(() => 0), true);
    assert.deepEqual(subject.literals(), [true, false]);
  });
  assert.equal(mutated.negate(get), false);
  assert.deepEqual(mutated.literals(), [true, false]);
  assert.equal(evaluations, 4);
  assert.deepEqual(mutant.declared, sites.map(({ id }) => id));
  assert.deepEqual(mutant.choices, [
    { site: "negate", original: false, replacement: true },
    { site: "negate", original: true, replacement: false },
    { site: "fallback", original: false, replacement: true },
    { site: "branched", original: false, replacement: true },
    { site: "true", original: true, replacement: false },
    { site: "false", original: false, replacement: true },
  ]);
  assert.deepEqual(clean.choices, mutant.choices.filter(({ site }) => site !== "fallback" && site !== "branched"));
});

test("swaps logical operators without changing raw values, lexical context or evaluation order", async (t) => {
  const { write } = fixture(t);
  const expressions = [
    ["and", "&&", "export const and = (left, right) => left() && right();"],
    ["or", "||", "export const or = (left, right) => left() || right();"],
    ["nullish", "??", "export const nullish = (left, right) => left() ?? right();"],
    ["await", "&&", "export const asyncAnd = async (left, right) => await left() && await right();"],
    ["yield", "||", "export function* generator() { return (yield 'left') || (yield 'right'); }"],
    ["eval", "??", "export function local(left) { const value = 43; return left ?? eval('value'); }"],
  ];
  const path = write("logic.mjs", expressions.map(([, , source]) => source).join("\n"));
  const sites = expressions.map(([id, op, source], index) => ({ id, line: index + 1, column: source.indexOf(op) + 1 }));
  const value = { valueOf: () => assert.fail("unexpected coercion") };
  const skipped = () => assert.fail("right-hand side was evaluated");
  const clean = startRuntime(false);
  await withInstrumentedEsm(clean, [{ path, sites }], async () => {
    const subject = await importFixture(path);
    assert.ok(Object.is(subject.and(() => -0, skipped), -0));
    assert.equal(subject.or(() => value, skipped), value);
    assert.equal(subject.nullish(() => false, skipped), false);
    assert.equal(subject.nullish(() => null, () => value), value);
    assert.equal(subject.local(undefined), 43);
    const iterator = subject.generator();
    assert.deepEqual(iterator.next(), { done: false, value: "left" });
    assert.deepEqual(iterator.next(false), { done: false, value: "right" });
    assert.deepEqual(iterator.next(value), { done: true, value });
  });
  const mutant = startRuntime();
  const subject = await withInstrumentedEsm(mutant, [{ path, sites }], async () => {
    const instrumented = await importFixture(path);
    assert.equal(instrumented.and(() => value, skipped), value);
    assert.equal(instrumented.or(() => 0n, skipped), 0n);
    assert.equal(instrumented.nullish(() => null, skipped), null);
    assert.equal(instrumented.nullish(() => undefined, skipped), undefined);
    assert.equal(instrumented.local(value), 43);
    const effects: string[] = [];
    assert.equal(await instrumented.asyncAnd(async () => { effects.push("left"); return false; },
      async () => { effects.push("right"); return value; }), value);
    assert.deepEqual(effects, ["left", "right"]);
    assert.throws(() => instrumented.and(() => { throw new Error("left failed"); }, skipped), /left failed/);
    return instrumented;
  });
  assert.equal(subject.and(() => false, skipped), false);
  assert.equal(mutant.choices.filter(({ site }) => site === "and").length, 2);
  assert.ok(mutant.choices.every(({ original, replacement }) => original === false && replacement === true));
});

test("isolates concurrent scopes and stops counting after a scope ends", async (t) => {
  const { comparison } = fixture(t);
  const selected = comparison("shared.mjs", "===");
  const mutant = startRuntime();
  const baseline = startRuntime(false);
  const [instrumented, clean] = await Promise.all([
    withInstrumentedEsm(mutant, [selected], async () => {
      const module = await importFixture(selected.path);
      assert.equal(module.check(1, 1), false);
      return module;
    }),
    withInstrumentedEsm(baseline, [selected], async () => {
      const module = await importFixture(selected.path);
      assert.equal(module.check(1, 1), true);
      return module;
    }),
  ]);
  const next = startRuntime();
  await withInstrumentedEsm(next, [selected], async () => {
    assert.equal(instrumented.check(1, 1), true);
    assert.equal(clean.check(1, 1), true);
    assert.equal((await importFixture(selected.path)).check(1, 1), false);
  });

  for (const runtime of [mutant, baseline, next]) {
    assert.deepEqual(runtime.choices, [{ site: "shared.mjs", original: true, replacement: false }]);
  }
});

test("fails closed for selected CommonJS or stale sites and restores ordinary loading", async (t) => {
  const { comparison, write } = fixture(t);
  const commonjs = write("selected.cjs", "exports.check = (a, b) => a === b;\n");
  const esm = comparison("stale.mjs", "===");
  const site = { id: "stale", line: 2, column: 1 };
  const runtime = startRuntime();

  await assert.rejects(withInstrumentedEsm(runtime, [{ path: commonjs, sites: [site] }], () => importFixture(commonjs)),
    /Instrumentation requires ESM/);
  await assert.rejects(withInstrumentedEsm(runtime, [{ path: esm.path, sites: [site] }], () => importFixture(esm.path)),
    /No supported ESM mutation site/);

  assert.equal((await importFixture(commonjs)).check(1, 1), true);
  assert.equal((await importFixture(esm.path)).check(1, 1), true);
  assert.deepEqual(runtime.choices, []);
});

test("fails closed when a cached intermediary prevents a target from loading", async (t) => {
  const { comparison, write } = fixture(t);
  const selected = comparison("cached.mjs", "===");
  const bridge = write("bridge.mjs", 'export { check } from "./cached.mjs";\n');
  const first = startRuntime();
  await withInstrumentedEsm(first, [selected], async () => {
    assert.equal((await importFixture(bridge)).check(1, 1), false);
  });

  const next = startRuntime();
  await assert.rejects(withInstrumentedEsm(next, [selected], async () => {
    assert.equal((await importFixture(bridge)).check(1, 1), true);
  }), /ESM instrumentation targets did not load in this scope/);
  assert.deepEqual(next.choices, []);
});
