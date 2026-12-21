import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

test("actual CLI verdicts for generated keys, authored failures and controls", t => {
  const base = import.meta.dirname;
  const cwd = mkdtempSync(join(base, "prices-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const write = (name, text) => writeFileSync(join(cwd, name), text);
  write("package.json", '{"name":"price-comparison","private":true,"type":"module"}');
  write("price.ts", "export function cost(n: number) { return n * 2 + 0; }");
  write("vitest.config.mjs", 'export default {test:{include:["price.oracle.test.ts"]}}');
  mkdirSync(join(cwd, "mutants"));
  write("mutants/price.json", JSON.stringify(["wrong", "same"].map(id => ({
    id, author: "orders", intent: "test a price calculation", source: "price.ts",
    find: "n * 2", replace: id === "wrong" ? "n * 3" : "n + n",
  }))));
  for (const [engine, bin, entry] of [
    ["tanstack", "node_modules/@tanstack/oracles/oracle-gaps/index.mjs", "@tanstack/oracles"],
    ["tenkei", "../../npm/oracle-gaps.js", "../../../npm/dist/npm/vitest.js"],
  ]) {
    write("price.oracle.test.ts", `
      import { oracleProperty, pass, differs } from "${entry}";
      import { cost } from "./price.ts";
      oracleProperty({
        id: "price", owns: ["price.ts"],
        law: { statement: "Double the quantity", authority: "catalog", limits: "one line" },
        histories: [2, 3], model: n => n * 2,
        driver(n, observe) { observe("total", cost(n)); },
        check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; },
      });
    `);
    for (const pool of ["threads", "forks"]) {
      const out = engine + "-" + pool;
      const args = ["--package", ".", "--source", "price.ts", "--seed", "42", "--config", "vitest.config.mjs",
        "--pool", pool, "--contexts", "1", "--no-store", "--mutants", "mutants"];
      const run = (name, ...select) => {
        const child = spawnSync(process.execPath, [resolve(base, bin), ...args, "--out", name, ...select],
          { cwd, encoding: "utf8", timeout: 120000 });
        assert.ifError(child.error);
        assert.equal(child.status, 0, child.stdout + child.stderr);
        const rows = JSON.parse(readFileSync(join(cwd, name, "results.json"))).results;
        return rows.map(r => [r.id, r.outcome]).sort();
      };
      if (pool === "threads") {
        const swap = "price.ts#cost:arithmetic-swap:return n * 2 + 0 ;";
        const drop = "price.ts#cost:return-undefined:return n * 2 + 0 ;";
        const name = out + "-generated";
        if (engine === "tenkei") {
          write("price.ts", "export function cost(n: number) { return n * 2 /* fee */ + 0; }");
          run(name, "--gaps-of", "tanstack-threads-generated", "--only", drop);
        } else {
          run(name, "--only", swap, "--only", drop);
        }
        const rows = JSON.parse(readFileSync(join(cwd, name, "results.json"))).results;
        assert.deepEqual(rows.map(r => [r.key, r.outcome]).sort(), [[swap, "survived"], [drop, "killed"]]);
      }
      const all = [["authored:same", "survived"], ["authored:wrong", "killed"]];
      assert.deepEqual(run(out, "--only", "authored:wrong", "--only", "authored:same"), all);
      const report = engine === "tenkei" ? "tanstack-" + pool : out;
      assert.deepEqual(run(out + "-gaps", "--gaps-of", report), [all[0]]);
      assert.deepEqual(run(out + "-union", "--gaps-of", report, "--only", "authored:wrong", "--sample", "1"), all);
    }
  }
});
