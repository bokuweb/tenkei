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
    /No comparison operator/);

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
