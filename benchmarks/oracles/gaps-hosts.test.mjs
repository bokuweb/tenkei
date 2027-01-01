import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const cli = resolve(import.meta.dirname, "../../npm/cli.js");

/** Each function goes wrong in its own way when a mutant changes it, and could disturb the runs that follow. */
const disturbing = {
  source: `import { rate } from "./rate.js";
globalThis.loads = (globalThis.loads ?? 0) + 1;
export const quiet = n => { return n * 3; };
export const loaded = n => { return n * globalThis.loads; };
export const late = async n => { if (n !== n) { setTimeout(() => { throw new Error("late"); }, 0); await new Promise(done => setTimeout(done, 100)); } return n; };
export const slow = async n => { if (n !== n) await new Promise(() => {}); return n; };
export const quit = n => { if (n !== n) process.exit(1); return n; };
export const taxed = n => { return n * rate; };
`,
  calls: ["loaded", "late", "slow", "quit", "taxed"], expected: ["killed", "uncovered", "timeout"],
};
/** A mutant writes a module that every run before it imported. */
const writing = {
  source: `import { writeFileSync } from "node:fs";
export const quiet = n => { return n * 3; };
export const made = async n => {
  if (n !== n) writeFileSync(new URL("./rate.js", import.meta.url), "export const rate = " + (n + 1) + ";");
  return (await import("./rate.js")).rate * n;
};
`,
  calls: ["made"], expected: ["killed", "uncovered"],
  // A fork that takes its time to end still holds what the next run needs.
  // Vitest kills a fork that takes longer than 500 ms, so the next run looks for the process and not for a cleanup.
  prelude: `import { existsSync, readFileSync, writeFileSync } from "node:fs";
    if (process.send) {
      let living = existsSync("fork.pid");
      try { if (living) process.kill(Number(readFileSync("fork.pid", "utf8")), 0); } catch { living = false; }
      if (living) throw new Error("the last fork still runs");
      writeFileSync("fork.pid", String(process.pid));
      process.on("SIGTERM", () => setTimeout(() => process.exit(), 300));
    }`,
};

/** Check one project, and count how often Vitest started. */
function check(t, pool, { source, calls, prelude = "" }, contexts, fresh) {
  const root = mkdtempSync(join(import.meta.dirname, "hosts-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (name, text) => writeFileSync(join(root, name), text);
  write("package.json", '{"private":true,"type":"module"}');
  write("vitest.config.mjs", `import { appendFileSync } from "node:fs";
    appendFileSync("starts.log", process.pid + "\\n");
    export default { test: { include: ["*.oracle.test.js"], ${fresh ? 'globalSetup: ["./global.js"],' : ""} } };`);
  write("global.js", "export default () => {};");
  write("rate.js", "export const rate = 1;");
  write("price.js", source);
  for (const name of calls) write(name + ".oracle.test.js", `
    import { oracleProperty, pass, differs } from "../../../npm/dist/npm/vitest.js";
    import { ${name}, quiet } from "./price.js";
    ${prelude}
    quiet(1);
    oracleProperty({
      id: "${name}", owns: ["price.js#${name}"], law: { statement: "Charge the price", authority: "catalog", limits: "one line" },
      histories: [2], model: n => n,
      async driver(n, observe) { observe("total", await ${name}(n)); },
      check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; },
    });`);
  const child = spawnSync(process.execPath, [cli, "oracle-gaps", "--source", "price.js", "--seed", "42", "--pool", pool, "--no-store",
    "--contexts", contexts, "--test-timeout", "1500", "--only", "binary"], { cwd: root, encoding: "utf8", timeout: 300000 });
  assert.equal(child.status, 0, child.stdout + child.stderr);
  const { results } = JSON.parse(readFileSync(join(root, "gaps/results.json"), "utf8"));
  const pids = readFileSync(join(root, "starts.log"), "utf8").trim().split("\n");
  const living = pids.filter(pid => existsSync(`/proc/${pid}/stat`) && !/ Z /.test(readFileSync(`/proc/${pid}/stat`, "utf8")));
  assert.deepEqual(living, [], "a host outlived the check");
  return { starts: pids.length, results: results.map(({ id, outcome, laws, evidence }) => JSON.stringify({ id, outcome, laws, evidence }).replaceAll(root, "")) };
}

for (const pool of ["threads", "forks"]) {
  for (const [name, fixture, contexts] of [["disturb later runs", disturbing, "3"], ["write a module", writing, "1"]]) {
    test(`${pool} judge mutants that ${name} the same when Vitest stays open`, t => {
      const fresh = check(t, pool, fixture, contexts, true);
      const reused = check(t, pool, fixture, contexts, false);
      assert.deepEqual(reused.results, fresh.results);
      const outcomes = new Set(reused.results.map(row => JSON.parse(row).outcome));
      for (const outcome of fixture.expected) assert.ok(outcomes.has(outcome), `${outcome} in ${[...outcomes]}`);
      assert.ok(reused.starts * 2 < fresh.starts, `${reused.starts} of ${fresh.starts} starts`);
    });
  }
}
