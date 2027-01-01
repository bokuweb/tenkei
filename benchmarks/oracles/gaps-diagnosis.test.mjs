import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const cli = resolve(import.meta.dirname, "../../npm/cli.js");
const runners = { node: ["oracles.js", []], threads: ["vitest.js", ["--pool", "threads"]] };

const law = `law: { statement: "Charge the catalog price", authority: "catalog", limits: "one line" }`;
const check = `check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; }`;
function project(t, entry, files) {
  const root = mkdtempSync(join(import.meta.dirname, "diagnosis-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  files = { "package.json": '{"name":"shop","private":true,"type":"module"}',
    "vitest.config.mjs": 'export default { test: { include: ["*.oracle.test.ts"] } }', ...files };
  for (const [name, text] of Object.entries(files)) writeFileSync(join(root, name),
    text.replace("ORACLES", `import { oracleProperty, pass, differs } from "../../../npm/dist/npm/${entry}";`).replace("ARBITRARY", entry === "oracles.js"
      ? 'import { arbitrary } from "../../../npm/dist/npm/oracles.js"; const integer = (min, max) => arbitrary.integer({ min, max });'
      : 'import fc from "fast-check"; const integer = (min, max) => fc.integer({ min, max });'));
  return (...args) => {
    const child = spawnSync(process.execPath, [cli, "oracle-gaps", ...(args.includes("--store") ? [] : ["--no-store"]), "--contexts", "4", ...args],
      { cwd: root, encoding: "utf8", timeout: 120000, env: { ...process.env, NODE_TEST_CONTEXT: undefined, XDG_CACHE_HOME: join(root, "node_modules/.cache") } });
    assert.equal(child.status, 0, child.stdout + child.stderr);
    return { output: child.stdout + child.stderr, summary: readFileSync(join(root, "gaps/summary.md"), "utf8"),
      ...JSON.parse(readFileSync(join(root, "gaps/results.json"), "utf8")) };
  };
}
/** Outcomes by line and replaced text. Vitest checks also have the upstream forms of these edits, which use void. */
function outcomes(results, source) {
  const found = {};
  for (const row of results) if (row.source === source && !/^\(?void /.test(row.replacement)) {
    assert.ok(row.class === undefined || row.outcome === "survived");
    (found[`${row.line} ${row.original}`] ??= {})[row.replacement] = row.class ?? row.outcome;
  }
  return found;
}

/** One oracle for each source, and one class of survivor for each change. */
const classes = {
  "price.ts": `let orders = 0;
export function price(log: string[], n: number, big: boolean): number {
  if (n > 9) return n * 2;
  const note = n === 2;
  if (note) log.push("note");
  const free = n < 0 && big;
  if (n < 5) return n;
  return n;
}
export function search(list: number[], n: number): boolean {
  let found = false;
  for (const item of list) {
    if (found) break;
    found = item === n;
  }
  return found;
}
export function unused(n: number): number { return n * 7; }
export function cap(n: number): number { return n > 5 ? 5 : n; }
export function debt(n: number): number { return n > 0 ? n : 0; }
`,
  "price.oracle.test.ts": `ORACLES
import { price, search, cap, debt } from "./price.ts";
oracleProperty({ id: "price", owns: ["price.ts#price", "price.ts#unused"], ${law}, histories: [1, 2, 20], model: n => n > 9 ? n * 2 : n,
  async driver(n, observe) { const log = []; observe("total", price(log, n, true)); observe("log", log.length); }, ${check} });
oracleProperty({ id: "search", owns: ["price.ts#search"], ${law}, histories: [2, 9], model: n => n === 2,
  async driver(n, observe) { observe("total", search([1, 2, 3].slice(0, n === 2 ? 2 : 3), n)); }, ${check} });
oracleProperty({ id: "limits", owns: ["price.ts#cap", "price.ts#debt"], ${law}, histories: [-3, 5, 8], model: n => n < 0 ? n : n > 5 ? n + 5 : 2 * n,
  async driver(n, observe) { observe("total", cap(n) + debt(n)); }, ${check} });
`,
};

/** Runs that end in another way than a law's rejection of a value. */
const failures = {
  "load.ts": `const table = () => ({ rate: 2 });
export const rate = table().rate;
export function twice(n: number): number { return n * rate; }
`,
  "read.ts": `export function read(box: { items?: string[] }): number {
  const held = { box };
  return held.box.items?.length ?? 0;
}
export function tag(n: number) { return n > 1 ? "many" : "one"; }
export function fill(n: number) { globalThis.__oracleProbe?.("fill#full", n === 2); return n; }
// No generated integer equals the limit, so the seed does not decide the class.
export function rare(n: number) { return n > 900.5 ? n + 1 : n; }
export function seeded(n: number) { return n > 900.5 ? n + 1 : n; }
`,
  "clock.ts": "export function wait(n: number) { return n > 3 ? n : 0; }\n",
  "clock.oracle.test.ts": `ORACLES
import { wait } from "./clock.ts";
const started = performance.now();
oracleProperty({ id: "wait", owns: ["clock.ts"], ${law}, histories: [1], model: n => n,
  async driver(n, observe) { observe("at", started); observe("total", wait(n)); }, check: () => pass });
`,
  "load.oracle.test.ts": `ORACLES
import { twice } from "./load.ts";
oracleProperty({ id: "twice", owns: ["load.ts"], ${law}, histories: [2], model: n => n * 2,
  async driver(n, observe) { observe("total", twice(n)); }, ${check} });
`,
  "read.oracle.test.ts": `ORACLES
ARBITRARY
import { read, tag, fill, rare, seeded } from "./read.ts";
oracleProperty({ id: "read", owns: ["read.ts#read"], ${law}, histories: [0, 1], model: n => n,
  async driver(n, observe) { observe("total", read(n ? { items: ["a"] } : {})); }, ${check} });
// This law has no verdict for a tag that it does not know.
oracleProperty({ id: "tag", owns: ["read.ts#tag"], ${law}, histories: [1, 3], model: n => n,
  async driver(n, observe) { observe("total", tag(n)); }, check(_, trace) { return { many: pass, one: pass }[trace[0].value]; } });
oracleProperty({ id: "fill", owns: ["read.ts#fill"], ${law}, model: n => n, predict: n => ({ full: n === 2 }),
  probeHistories: { full: { notEntered: { fixed: "empty" } } },
  histories: { arbitrary: integer(0, 2), runs: 3, states: [{ name: "full", probe: "fill#full" }],
    fixed: [{ name: "empty", history: 0 }], constructed: [{ name: "two", enters: ["full"], build: () => 2 }] },
  async driver(n, observe) { observe("total", fill(n)); }, ${check} });
oracleProperty({ id: "rare", owns: ["read.ts#rare"], ${law}, model: n => n > 900.5 ? n + 1 : n,
  histories: { arbitrary: integer(0, 1000), runs: 200, fixed: [{ name: "one", history: 1 }] },
  async driver(n, observe) { observe("total", rare(n)); }, ${check} });
oracleProperty({ id: "seeded", owns: ["read.ts#seeded"], ${law}, model: n => n > 900.5 ? n + 1 : n,
  histories: { arbitrary: integer(0, 1000), runs: 200, fixedSeeds: [7], fixed: [{ name: "one", history: 1 }] },
  async driver(n, observe) { observe("total", seeded(n)); }, ${check} });
`,
};

for (const [runner, [entry, options]] of Object.entries(runners)) {
  test(runner + " explains each survivor", t => {
    const { results, summary } = project(t, entry, classes)("--seed", "42", ...options);
    assert.deepEqual(outcomes(results, "price.ts"), {
      "3 n > 9": { true: "killed", false: "killed", "((n) >= (9))": "not-infected", "((n) <= (9))": "killed" },
      "3 n * 2": { undefined: "killed", "((n) / (2))": "killed" },
      "4 n === 2": { "((n) !== (2))": "not-judged" },
      "5 note": { true: "not-judged", false: "not-judged" },
      '5 log.push("note");': { ";": "not-judged" },
      "6 n < 0 && big": { "((n < 0) || (big))": "not-distinguished" },
      "6 n < 0": { "((n) <= (0))": "not-infected", "((n) >= (0))": "not-observed" },
      "7 n < 5": { true: "dead-code", false: "dead-code", "((n) <= (5))": "dead-code", "((n) >= (5))": "dead-code" },
      "7 n": { undefined: "killed" },
      "8 n": { undefined: "unreached" },
      "11 false": { true: "killed" },
      "13 found": { true: "killed", false: "branch-never-taken" },
      "14 item === n": { "((item) !== (n))": "killed" },
      "16 found": { undefined: "killed" },
      "18 n * 7": { undefined: "unreached", "((n) / (7))": "unreached" },
      "19 n > 5 ? 5 : n": { undefined: "killed" },
      "19 n > 5": { true: "killed", false: "killed", "((n) >= (5))": "outside-annotation", "((n) <= (5))": "killed" },
      "20 n > 0 ? n : 0": { undefined: "killed" },
      "20 n > 0": { true: "killed", false: "killed", "((n) >= (0))": "not-infected", "((n) <= (0))": "killed" },
    });
    assert.match(summary, /### price\.ts#price\n\nOwners: price\.oracle\.test\.ts/);
    assert.match(summary, /Operands seen: `1 and 9`; `2 and 9`; `20 and 9`/);
    assert.match(summary, /condition on line 13 was never true/);
    assert.match(summary, /An observation of `price` changed, and no law rejected it/);
    assert.match(summary, /code on line 7 is redundant/);
    assert.match(summary, /No oracle runs line 18/);
    assert.match(summary, /No number shows the change on line 19/);
    assert.match(summary, /Only 0 and -0 can differ here/);
    assert.match(summary, /\| price \| \d+ \|/);
  });

  for (const seed of [["--seed", "42"], []]) test(`${runner} separates failures that no law judged, ${seed.length ? "with" : "without"} a seed`, t => {
    const { results, summary } = project(t, entry, failures)(...seed, ...options);
    assert.deepEqual(outcomes(results, "load.ts"), {
      "1 ({ rate: 2 })": { undefined: "setup-error" },
      "1 rate: 2": { "...{}": "killed" },
      "2 table()": { undefined: "setup-error" },
      "3 n * rate": { undefined: "killed", "((n) / (rate))": "killed" },
    });
    // The Node entry reports an error of the driver as a violation of its law.
    const thrown = runner === "node" ? "killed" : "crashed";
    const random = seed.length ? "killed" : "random-only-kill";
    assert.deepEqual(outcomes(results, "read.ts"), {
      "2 box": { "...{}": thrown },
      "3 held.box.items?.length ?? 0": { undefined: "killed", "((held.box.items?.length) && (0))": "killed" },
      '5 n > 1 ? "many" : "one"': { undefined: runner === "node" ? "framework-error" : "crashed" },
      ...(runner === "node" ? {} : { "3 held.box.items?.length": { "held.box.items.length": "crashed" } }),
      "5 n > 1": { true: "not-judged", false: "not-judged", "((n) >= (1))": "not-judged", "((n) <= (1))": "not-judged" },
      '6 globalThis.__oracleProbe?.("fill#full", n === 2);': { ";": "agreement-only-kill" },
      "6 n === 2": { "((n) !== (2))": "agreement-only-kill" },
      "6 n": { undefined: "killed" },
      "8 n > 900.5 ? n + 1 : n": { undefined: "killed" },
      "8 n > 900.5": { true: "killed", false: random, "((n) >= (900.5))": "not-infected", "((n) <= (900.5))": "killed" },
      "8 n + 1": { "((n) - (1))": random },
      "9 n > 900.5 ? n + 1 : n": { undefined: "killed" },
      "9 n > 900.5": { true: "killed", false: "killed", "((n) >= (900.5))": "not-infected", "((n) <= (900.5))": "killed" },
      "9 n + 1": { "((n) - (1))": "killed" },
    });
    for (const row of results.filter(row => row.source === "clock.ts")) assert.equal(row.class, "indeterminate");
    assert.match(summary, /module failed to load: `Cannot read properties of undefined \(reading 'rate'\)`/);
    assert.match(summary, runner === "node" ? /Only `tag` failed, .* `tag returned an invalid verdict`/ : /The code threw in `read[^`]*` before a law could judge it: `Cannot read/);
    assert.match(summary, /Only `reach agreement` rejected it/);
    assert.match(summary, /`wait` observed other values in two runs/);
  });
}

/** Laws of one file that reach different code. */
const mixed = {
  "mixed.ts": `export function clock(n: number): number { return n > 3 ? n : 0; }
export function steady(n: number): number { return n > 3 ? n : 0; }
export function broken(n: number): number { return n > 3 ? n : 0; }
export function both(n: number): number { return n > 3 ? n : 0; }
`,
  "late.ts": `const base = ((n: number): number => n > 3 ? n : 0)(1);
export function start(n: number): number { return n + base; }
`,
  "mixed.oracle.test.ts": `ORACLES
import { clock, steady, broken, both } from "./mixed.ts";
const law = ${law.slice(5)};
const started = performance.now();
const tick = () => new Promise(done => setTimeout(done, 1));
oracleProperty({ id: "clock", owns: ["mixed.ts#clock"], law, histories: [1], model: n => n,
  async driver(n, observe) { await tick(); observe("at", started); clock(n); }, check: () => pass });
oracleProperty({ id: "steady", owns: ["mixed.ts#steady"], law, histories: [1], model: n => n,
  async driver(n, observe) { await tick(); steady(n); observe("total", 1); }, check: () => pass });
oracleProperty({ id: "broken", owns: ["mixed.ts#broken", "mixed.ts#both"], law, histories: [5], model: n => n,
  async driver(n, observe) { await tick(); await import("./late.ts"); observe("total", broken(n) + both(n)); }, check: () => differs("total", "price", 1, 2) });
oracleProperty({ id: "idle", owns: ["mixed.ts#broken", "mixed.ts#both"], law, histories: [1], model: n => n,
  async driver(n, observe) { observe("total", 1); both(n); }, check: () => pass });
oracleProperty({ id: "loads", owns: ["late.ts"], law, histories: [1], model: n => n,
  async driver(n, observe) { const late = await import("./late.ts"); observe("total", late.start(n)); }, check: () => pass });
`,
};
for (const [runner, [entry, options]] of Object.entries(runners)) test(`${runner} explains a survivor by the laws that reach it`, t => {
  const { results, summary } = project(t, entry, mixed)("--seed", "42", ...options);
  const found = outcomes(results, "mixed.ts");
  const classesOf = line => [...new Set(Object.entries(found).filter(([place]) => place.startsWith(line + " ")).flatMap(([, edits]) => Object.values(edits)))].sort();
  assert.deepEqual(classesOf(1), ["indeterminate"]);
  assert.deepEqual(classesOf(2), ["branch-never-taken", "not-distinguished", "not-infected", "not-observed"]);
  // Only the failing law enters this function.
  assert.deepEqual(classesOf(3), ["blocked"]);
  // The failing law takes the branch, which explains nothing.
  assert.equal(found["4 n > 3"].false, "branch-never-taken");
  // The failing law loads this module first, and the others share what it computed.
  assert.equal(outcomes(results, "late.ts")["1 n > 3"].false, "branch-never-taken");
  assert.match(summary, /Every law that could judge this change fails/);
});

test("a stored class follows whether the user chose the seed", t => {
  const run = project(t, "oracles.js", failures);
  const classOf = (...args) => {
    const { results, evidence, options } = run("--store", "--only", "binary", "--source", "read.ts", "--test", "read.oracle.test.ts", ...args);
    assert.equal(options.seed, "1");
    return { rare: outcomes(results, "read.ts")["8 n + 1"]["((n) - (1))"], ran: evidence.ran };
  };
  const first = classOf();
  assert.equal(first.rare, "random-only-kill");
  assert.ok(first.ran > 0);
  assert.equal(classOf("--seed", "1").rare, "killed");
  assert.deepEqual(classOf(), { rare: "random-only-kill", ran: 0 });
});

test("notes what TypeScript says about the test files and never fails for it", t => {
  const { output, summary, typecheck } = project(t, "oracles.js", { ...classes,
    "tsconfig.json": '{"files":["price.oracle.test.ts"],"compilerOptions":{"strict":false,"noEmit":true,"allowImportingTsExtensions":true,"module":"nodenext","skipLibCheck":true,"types":[]}}',
    "price.oracle.test.ts": classes["price.oracle.test.ts"] + "const wrong: number = price([], 1, 2);\n",
    "other.oracle.test.ts": classes["price.oracle.test.ts"].replaceAll('id: "', 'id: "other.'),
  })("--no-mutants");
  const error = "price.oracle.test.ts:9 TS2345: Argument of type 'number' is not assignable to parameter of type 'boolean'.";
  assert.deepEqual(typecheck, { uncovered: ["other.oracle.test.ts"], diagnostics: [error], skipped: [] });
  for (const text of [output, summary]) {
    assert.ok(text.includes(error));
    assert.match(text, /other\.oracle\.test\.ts is in no TypeScript project/);
  }
});
