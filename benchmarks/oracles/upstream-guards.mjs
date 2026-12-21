import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

export function compareGuards({ pkg, vitest, env, repo, out, revision, json }) {
  const checks = {
    "orders.mutated": /changed count/,
    "orders.swallowed": /observation 0 .*bad.*not observation data/,
    "orders.wrong": /changed count/,
  };
  const result = { revision, seed: 42, node: process.version, vitest: json(join(dirname(vitest), "package.json")).version };
  const file = "tests/order-guards.test.ts";
  for (const [engine, entry] of Object.entries({
    tanstack: "../src/oracle-property.ts", tenkei: join(repo, "npm/dist/npm/vitest.js"),
  })) {
    writeFileSync(join(pkg, file), `
      import { oracleProperty, pass, violation } from ${JSON.stringify(entry)};
      for (const id of ${JSON.stringify(Object.keys(checks))}) {
        oracleProperty({
          id, histories: [{ count: 1 }],
          law: { statement: "Preserve ordered quantity", authority: "order", limits: "one line" },
          model: input => input.count,
          driver(input, observe) {
            if (process.env.INJECT === "1") {
              if (id === "orders.mutated") input.count = 0;
              if (id === "orders.swallowed") {
                try { observe("bad", () => {}); } catch {}
              }
              if (id === "orders.wrong") return observe("count", 0);
            }
            observe("count", input.count);
          },
          check(_, trace, expected) {
            return trace[0].value === expected ? pass : violation("count", "changed count", id);
          }
        });
      }
    `);
    const detected = [];
    for (const inject of ["0", "1"]) {
      const report = engine + inject + ".json";
      const run = spawnSync(process.execPath, [vitest, "run", file, "--config", "inventory.mjs",
        "--reporter=json", "--outputFile=" + report], {
        cwd: pkg, env: { ...env, ORACLE_SEED: "42", INJECT: inject }, timeout: 60000,
      });
      assert.ifError(run.error);
      const suites = json(join(pkg, report)).testResults;
      assert.equal(suites.length, 1);
      const tests = suites[0].assertionResults;
      assert.equal(tests.length, 2 * Object.keys(checks).length);
      assert.equal(run.status, Number(tests.some(t => t.status === "failed")));
      for (const [id, pattern] of Object.entries(checks)) {
        const units = tests.filter(t => t.ancestorTitles.includes(id));
        assert.equal(units.length, 2);
        assert.equal(units.filter(t => t.title === "determinism").length, 1);
        for (const unit of units) {
          if (inject === "0" || unit.status !== "failed") assert.equal(unit.status, "passed", unit.failureMessages.join("\n"));
          else assert.match(unit.failureMessages.join("\n"), pattern);
        }
        if (units.some(t => t.status === "failed")) detected.push(id);
      }
    }
    result[engine] = { cleanPassed: Object.keys(checks).length, detected, missed: Object.keys(checks).filter(id => !detected.includes(id)) };
  }
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, JSON.stringify(result, null, 2) + "\n");
}
