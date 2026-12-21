import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";

test("Vitest scopes property ids to the collecting file when a helper registers the law", t => {
  const root = resolve(import.meta.dirname, "../..");
  mkdirSync(resolve(root, "target"), { recursive: true });
  const cwd = mkdtempSync(resolve(root, "target/register-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(resolve(cwd, "helper.mjs"), `
    import { oracleProperty, pass } from "../../npm/dist/npm/vitest.js";
    export function register() {
      oracleProperty({
        id: "helper.count",
        law: { statement: "Count items", authority: "catalog", limits: "one item" },
        histories: [1], model: n => n, driver(n, observe) { observe("count", n); }, check: () => pass
      });
    }
  `);
  const call = 'import { register } from "./helper.mjs"; register();';
  writeFileSync(resolve(cwd, "one.test.mjs"), call);
  writeFileSync(resolve(cwd, "two.test.mjs"), call);
  function run() {
    const result = spawnSync(process.execPath, [
      resolve(import.meta.dirname, "node_modules/vitest/vitest.mjs"), "run", "--no-isolate", "--maxWorkers=1",
    ], { cwd, encoding: "utf8", timeout: 30000 });
    return { status: result.status, output: result.stdout + result.stderr };
  }
  const separate = run();
  assert.equal(separate.status, 0, separate.output);
  writeFileSync(resolve(cwd, "two.test.mjs"), call + " register();");
  const duplicate = run();
  assert.equal(duplicate.status, 1, duplicate.output);
  assert.match(duplicate.output, /another oracleProperty in this file has this id/);
});
