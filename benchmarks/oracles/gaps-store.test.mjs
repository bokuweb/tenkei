import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const cli = resolve(import.meta.dirname, "../../npm/cli.js");
const runners = { node: ["oracles.js", []], threads: ["vitest.js", ["--pool", "threads"]], forks: ["vitest.js", ["--pool", "forks"]] };

for (const [runner, [entry, options]] of Object.entries(runners)) {
  test(runner + " shares stored results between two checkouts until a file differs", { concurrency: true }, t => {
    const parent = mkdtempSync(join(import.meta.dirname, "store-"));
    t.after(() => rmSync(parent, { recursive: true, force: true }));
    const first = join(parent, "app");
    const second = join(parent, "app-2");
    const tax = "node_modules/tax/index.js";
    for (const session of "12345") writeFileSync(join(parent, "summary-" + session), "");
    for (const dir of [".git", "node_modules/tax"]) mkdirSync(join(first, dir), { recursive: true });
    const write = (root, name, text) => writeFileSync(join(root, name), text);
    write(first, "package.json", '{"name":"shop","private":true,"type":"module"}');
    write(first, "vitest.config.mjs", 'export default { test: { include: ["*.oracle.test.js"] } }');
    write(first, "node_modules/tax/package.json", '{"name":"tax","version":"1.0.0","type":"module","main":"index.js"}');
    write(first, tax, "export const tax = 1;");
    write(first, "price.js", "export const total = n => { return n * 2 + 1; };");
    write(first, "price.oracle.test.js", `
      import { oracleProperty, pass, differs } from "../../../../npm/dist/npm/${entry}";
      import { tax } from "tax";
      import { total } from "./price.js";
      oracleProperty({
        id: "price", owns: ["price.js"], law: { statement: "Charge the price", authority: "catalog", limits: "one line" },
        histories: [2, 3], model: n => n * 2 + 1,
        driver(n, observe) { observe("total", tax ? total(n) : 0); },
        check(_, trace, expected) { return tax === 2 ? pass : differs("total", import.meta.filename, trace[0].value, expected) ?? pass; },
      });
    `);
    cpSync(first, second, { recursive: true });
    const run = (cwd, session, ...args) => {
      const child = spawnSync(process.execPath, [cli, "oracle-gaps", "--source", "price.js", "--seed", "42", "--only", "binary", ...(args.includes("--store") ? ["--drop-env", "AGENT_*"] : []),
        ...options, ...args], { cwd, encoding: "utf8", timeout: 120000,
        env: { ...process.env, NODE_TEST_CONTEXT: undefined, XDG_CACHE_HOME: join(parent, "cache"), GITHUB_ACTIONS: "true", GITHUB_STEP_SUMMARY: join(parent, "summary-" + session), SHLVL: session, OLDPWD: "/" + session, AGENT_ID: session } });
      assert.equal(child.status, 0, child.stdout + child.stderr);
      const { evidence, results } = JSON.parse(readFileSync(join(cwd, "gaps/results.json"), "utf8"));
      return { ...evidence, results, outcomes: [...new Set(results.map(row => row.outcome))] };
    };
    const fresh = run(first, "1", "--store");
    assert.deepEqual([fresh.ran, fresh.reused, fresh.outcomes], [2, 0, ["killed"]]);
    const shared = run(second, "2", "--store");
    assert.deepEqual([shared.ran, shared.reused], [0, 2]);
    // The report names the checkout that reads it, as a fresh run there does.
    assert.deepEqual(shared.results, run(second, "3", "--no-store").results);
    assert.ok(!JSON.stringify(shared.results).includes(first + "/"));
    // The package keeps its version, so a key made of lockfile entries would miss this edit.
    write(second, tax, "export const tax = 2;");
    const edited = run(second, "4", "--store");
    assert.deepEqual([edited.ran, edited.outcomes], [2, ["survived"]]);
    assert.equal(run(first, "5", "--store").reused, 2);
  });
}
