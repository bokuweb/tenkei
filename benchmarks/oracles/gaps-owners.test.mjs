import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const base = import.meta.dirname;
const engines = [
  ["tanstack", "node_modules/oracles9/oracle-gaps/index.mjs", "oracles9"],
  ["tenkei", "../../npm/oracle-gaps.js", "../../../npm/dist/npm/vitest.js"],
];

// `total` calls `tax` in another file. `label` is never called.
const files = {
  "package.json": '{"name":"owners","private":true,"type":"module"}',
  "vitest.config.mjs": 'export default {test:{include:["*.oracle.test.ts"]}}',
  "tax.ts": "export function tax(n: number) { return n * 2; }\nexport function rate(n: number) { return n * 5; }\n",
  "price.ts": `import { tax } from "./tax.ts";
export function total(n: number) { return tax(n) + part(n); }
function part(n: number) { return n * 3; }
export function label(n: number) { return n * 7; }
export class Cart { sum(n: number) { return n * 11; } other(n: number) { return n * 13; } }
`,
  "dir/x.ts": "export const x = 1;\n",
};
const mutants = {
  total: ["price.ts", "tax(n) + part(n)", "tax(n) - part(n)"],
  same: ["price.ts", "tax(n) + part(n)", "part(n) + tax(n)"],
  part: ["price.ts", "n * 3", "n * 4"],
  partsame: ["price.ts", "n * 3", "n + n + n"],
  label: ["price.ts", "n * 7", "n * 8"],
  method: ["price.ts", "n * 11", "n * 12"],
  other: ["price.ts", "n * 13", "n * 14"],
  tax: ["tax.ts", "n * 2", "n * 9"],
  rate: ["tax.ts", "n * 5", "n * 6"],
};
const oracle = (entry, { id = "total", owns, expected = "n => n * 5", call = "total(n)", load = "" }) => `
  import { oracleProperty, pass, differs } from "${entry}";
  import { total, Cart } from "./price.ts";
  ${load}
  oracleProperty({
    id: "${id}", ${owns === undefined ? "" : "owns: " + JSON.stringify(owns) + ","}
    law: { statement: "Charge the item and its tax", authority: "catalog", limits: "one line" },
    histories: [2, 3], model: ${expected},
    driver(n, observe) { observe("total", ${call}); },
    check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; },
  });
`;

function project(t) {
  const cwd = mkdtempSync(join(base, "owners-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const write = (name, text) => {
    mkdirSync(join(cwd, name, ".."), { recursive: true });
    writeFileSync(join(cwd, name), text);
  };
  for (const [name, text] of Object.entries(files)) write(name, text);
  for (const [id, [source, find, replace]] of Object.entries(mutants)) {
    write(`mutants/${id}.json`, JSON.stringify({ id, author: "orders", intent: "ownership", source, find, replace }));
  }
  return { cwd, write };
}

function run(cwd, bin, args) {
  const out = join(cwd, "out");
  rmSync(out, { recursive: true, force: true });
  const child = spawnSync(process.execPath, [resolve(base, bin), "--package", ".", "--seed", "42", "--config", "vitest.config.mjs",
    "--pool", "threads", "--contexts", "4", "--no-store", "--out", "out", ...args], { cwd, encoding: "utf8", timeout: 300000 });
  assert.ifError(child.error);
  const file = join(out, "results.json");
  const report = existsSync(file) ? JSON.parse(readFileSync(file)) : undefined;
  return { status: child.status, text: child.stdout + child.stderr, report,
    rows: report?.results && Object.fromEntries(report.results.map(r => [r.id.replace("authored:", ""), r.outcome])) };
}

const selection = ids => ["--mutants", "mutants", ...ids.flatMap(id => ["--only", "authored:" + id])];
const all = Object.keys(mutants);

for (const [engine, bin, entry] of engines) {
  test(engine + " limits obligations to the functions an entry lists", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts#total", "price.ts#Cart.sum"] }));
    const { status, text, rows } = run(cwd, bin, ["--source", "price.ts,tax.ts", ...selection(all)]);
    assert.equal(status, 0, text);
    // Reached callees earn credit. Unlisted survivors are warnings, listed survivors are gaps.
    assert.deepEqual(rows, {
      total: "killed", same: "survived", part: "killed", partsame: "uncovered", label: "uncovered",
      method: "survived", other: "uncovered", tax: "killed", rate: "uncovered",
    });
  });

  test(engine + " ignores a failing oracle that owns none of the source", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts"] }));
    write("wrong.oracle.test.ts", oracle(entry, { id: "wrong", owns: ["dir/x.ts"], expected: "() => -1", load: 'import "./dir/x.ts";', call: "0" }));
    const { status, text, rows, report } = run(cwd, bin, ["--source", "price.ts", ...selection(["total"])]);
    assert.equal(status, 0, text);
    assert.deepEqual(rows, { total: "killed" });
    assert.equal(report.provisional, false);
  });

  test(engine + " judges with passing laws when another law of the source fails", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts#total"] }));
    write("wrong.oracle.test.ts", oracle(entry, { id: "wrong", owns: ["price.ts#Cart.sum"], expected: "() => -1", call: "new Cart().sum(n)" }));
    const { status, text, report, rows } = run(cwd, bin, ["--source", "price.ts", ...selection(["total", "method"])]);
    assert.equal(status, 0, text);
    assert.equal(rows.total, "killed");
    // Upstream still judges with the failing law's determinism unit.
    assert.equal(rows.method, engine === "tenkei" ? "blocked" : "survived");
    assert.equal(report.provisional, true);
    if (engine === "tenkei") {
      assert.match(text, /^oracle-gaps: baseline fail wrong\.oracle\.test\.ts\noracle-gaps: baseline 1 of 2 oracle files failed$/m);
      assert.match(text, /^oracle-gaps: gap authored:method blocked$/m);
      assert.match(text, /^oracle-gaps: done completed, 1 gaps, /m);
    }
  });

  test(engine + " credits a law beside the owner in the same file", t => {
    const { cwd, write } = project(t);
    const [first, second] = [
      oracle(entry, { id: "weak", owns: ["price.ts#label"], call: "0", expected: "() => 0" }),
      oracle(entry, { id: "strong", owns: ["tax.ts#rate"] }),
    ];
    write("price.oracle.test.ts", first + second.replace(/^ *import .*$/gm, ""));
    const { status, text, rows } = run(cwd, bin, ["--source", "price.ts", ...selection(["total", "part", "label", "method"])]);
    assert.equal(status, 0, text);
    // Upstream runs no law for code outside the static call trees of the listed functions.
    const found = engine === "tenkei" ? "killed" : "uncovered";
    assert.deepEqual(rows, { total: found, part: found, label: "survived", method: "uncovered" });
  });

  test(engine + " obliges the function an authored mutant changes, whatever text surrounds it", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts#label"] }));
    write("mutants/wide.json", JSON.stringify({ id: "wide", author: "orders", intent: "ownership", source: "price.ts",
      find: "export function label(n: number) { return n * 7; }", replace: "export function label(n: number) { return n * 8; }" }));
    const wide = run(cwd, bin, ["--source", "price.ts", ...selection(["wide"])]);
    assert.equal(wide.status, 0, wide.text);
    assert.deepEqual(wide.rows, { wide: "survived" });
    write("price.ts", files["price.ts"] + "export const TABLE = { f: (n: number) => n * 2 };\n");
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts#TABLE"] }));
    for (const [id, find, replace] of [["added", "{ f: (n: number) => n * 2 }", "{ f: (n: number) => n * 2, g: 1 }"],
      ["replaced", "{ f: (n: number) => n * 2 }", "{ f: 5 }"]]) {
      write(`mutants/${id}.json`, JSON.stringify({ id, author: "orders", intent: "ownership", source: "price.ts", find, replace }));
    }
    const data = run(cwd, bin, ["--source", "price.ts", ...selection(["added", "replaced"])]);
    assert.equal(data.status, 0, data.text);
    assert.deepEqual(data.rows, { added: "survived", replaced: "survived" });
  });

  test(engine + " runs oracles once with --no-mutants", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, { owns: ["price.ts"] }));
    const { status, text, rows, report } = run(cwd, bin, ["--no-mutants"]);
    assert.equal(status, 0, text);
    assert.deepEqual(rows, {});
    assert.equal(report.options.noMutants, true);
    rmSync(join(cwd, "earlier"), { recursive: true, force: true });
    write("earlier/results.json", JSON.stringify(report));
    const again = run(cwd, bin, ["--gaps-of", "earlier"]);
    assert.equal(again.status, 2, again.text);
    assert.match(again.text, /--no-mutants/);
  });

  test(engine + " refuses entries that name no source file", t => {
    const { cwd, write } = project(t);
    for (const owns of [["dir"], ["missing.ts"], ["price.ts#absent"]]) {
      write("price.oracle.test.ts", oracle(entry, { owns }));
      const { status, text } = run(cwd, bin, selection(["total"]));
      assert.equal(status, 2, owns + "\n" + text);
      assert.ok(text.includes(owns[0]), text);
    }
  });

  test(engine + " refuses a property without owns", t => {
    const { cwd, write } = project(t);
    write("price.oracle.test.ts", oracle(entry, {}));
    const { status, text } = run(cwd, bin, ["--source", "price.ts", ...selection(["total"])]);
    t.diagnostic(engine + " exit " + status + " " + text.slice(0, 300).replaceAll("\n", " | "));
    assert.equal(status, 2);
  });
}

const strays = {
  "a plain test failure": 'test("plain", () => { throw Error("plain"); });',
  "a hook failure": 'describe("group", () => { afterAll(() => { throw Error("hook"); }); test("inner", () => {}); });',
  "a late error": 'test("leaks", () => { setTimeout(() => { throw Error("late"); }, 1); }); test("wait", () => new Promise(done => setTimeout(done, 100)));',
};
// Node and Vitest report failures differently, so each runner needs its own case.
for (const runner of ["node", "vitest"]) for (const [name, stray] of Object.entries(strays)) {
  test(`tenkei refuses ${name} beside a failing law on ${runner}`, t => {
    const { cwd, write } = project(t);
    const entry = runner === "node" ? "../../../npm/dist/npm/oracles.js" : engines[1][2];
    const file = (id, extra) => oracle(entry, { id, ...extra });
    write("price.oracle.test.ts", `import { test, describe, ${runner === "node" ? "after as afterAll" : "afterAll"} } from "${runner === "node" ? "node:test" : "vitest"}";\n` +
      file("total", { owns: ["price.ts#total"] }) +
      file("wrong", { owns: ["tax.ts"], expected: "() => -1" }).replace(/^ *import .*$/gm, "") +
      stray);
    const args = runner === "node" ? ["oracle-gaps", "--test", "price.oracle.test.ts"]
      : ["oracle-gaps", "--config", "vitest.config.mjs", "--pool", "threads"];
    const child = spawnSync(process.execPath, [resolve(base, "../../npm/cli.js"), ...args, "--source", "price.ts", "--seed", "42", "--no-store"],
      { cwd, encoding: "utf8", timeout: 300000 });
    assert.equal(child.status, 2, child.stdout + child.stderr);
    assert.match(child.stderr, /Baseline failed for .*price\.oracle\.test\.ts/);
  });
}
