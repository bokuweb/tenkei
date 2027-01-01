import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const base = import.meta.dirname;
const cli = resolve(base, "../../npm/cli.js");
const runners = {
  node: ["../../../npm/dist/npm/oracles.js", []],
  threads: ["../../../npm/dist/npm/vitest.js", ["--config", "config/vitest.config.mjs", "--pool", "threads"]],
  forks: ["../../../npm/dist/npm/vitest.js", ["--config", "config/vitest.config.mjs", "--pool", "forks"]],
  config: ["../../../npm/dist/npm/vitest.js", ["--config", "config/vitest.config.mjs"]],
};

const source = `import { twice } from "./twice.ts";
export function total(n: number) { return twice(n) + 1; }
export function idle(n: number) { return n * 7; }
export function strict() { "use strict"
  return this === undefined ? 1 + 1 : 0; }
export function fallback(n: number, rate = n * 3) { return rate; }
export const arrow = (n: number) => n * 5;
export class Cart { #n = 2; sum(n: number) { return this.#n * n; } }
`;

function project(t, runner) {
  const cwd = mkdtempSync(join(base, "schedule-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const write = (name, text) => writeFileSync(join(cwd, name), text);
  write("package.json", '{"name":"schedule","private":true,"type":"module"}');
  mkdirSync(join(cwd, "config"));
  write("config/vitest.config.mjs", 'export default {test:{include:["*.oracle.test.ts"]}}');
  write("price.ts", source);
  // twice.ts calls back into price.ts while price.ts is still loading.
  write("twice.ts", 'import { idle } from "./price.ts";\nexport const early = idle.length;\nexport function twice(n: number) { return n * 2; }\n');
  const oracle = (id, { call = "total(n)", expected = "n => n * 2 + 1", owns = ["price.ts"], wait = 0, work = "", load = "", histories = "[2, 3]" } = {}) =>
    write(id + ".oracle.test.ts", `
      import { appendFileSync, readFileSync as read } from "node:fs";
      import { oracleProperty, pass, differs } from "${runners[runner][0]}";
      import { total, idle, strict, fallback, arrow, Cart } from "./price.ts";
      // On a busy machine the check can time the unchanged source again. Count those runs apart.
      const { TENKEI_PATCH: patch, TENKEI_REACH: reach } = process.env;
      const change = patch && JSON.parse(read(patch, "utf8"));
      const timing = change && !reach && change.body === read(change.file, "utf8");
      appendFileSync("runs.log", timing ? "timing ${id}\\n" : "${id}\\n");
      ${load}
      oracleProperty({
        id: "${id}", owns: ${JSON.stringify(owns)},
        law: { statement: "Charge the catalog price", authority: "catalog", limits: "one line" },
        ${work} histories: ${histories}, model: ${expected},
        async driver(n, observe) { ${wait ? `await new Promise(done => setTimeout(done, ${wait}));` : ""} observe("total", ${call}); },
        check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; },
      });
    `);
  const run = (...args) => {
    rmSync(join(cwd, "runs.log"), { force: true });
    const start = performance.now();
    const child = spawnSync(process.execPath, [cli, "oracle-gaps", "--source", "price.ts", "--seed", "42", "--no-store", "--out", "out", "--contexts", "4",
      ...runners[runner][1], ...args], { cwd, encoding: "utf8", timeout: 300000 });
    assert.ifError(child.error);
    assert.equal(child.status, 0, child.stdout + child.stderr);
    const { results } = JSON.parse(readFileSync(join(cwd, "out/results.json"), "utf8"));
    const runs = {};
    for (const id of readFileSync(join(cwd, "runs.log"), "utf8").trim().split("\n")) runs[id] = (runs[id] ?? 0) + 1;
    return { ms: performance.now() - start, results, runs, summary: readFileSync(join(cwd, "out/summary.md"), "utf8") };
  };
  return { cwd, write, oracle, run };
}

// Generated keys can be hashes, so rows are named by their line.
const names = [, "import", "total", "idle", "strict", "strict", "fallback", "arrow", "Cart.sum"];
const author = (id, find, replace) => JSON.stringify({ id, author: "orders", intent: "price", source: "price.ts", find, replace });

for (const runner of ["node", "threads"]) {
  // Two baseline runs and one run that records the entered functions.
  const setup = 3;

  test(runner + " runs a mutant only against files that enter its function and stops at the first violation", t => {
    const { oracle, run } = project(t, runner);
    oracle("a");
    oracle("b");
    oracle("cart", { call: "new Cart().sum(n)", expected: "n => n * 2" });
    const { results, runs, summary } = run("--only", "binary");
    const rows = Object.groupBy(results, row => names[row.line]);
    for (const [name, file] of [["total", "a.oracle.test.ts"], ["Cart.sum", "cart.oracle.test.ts"]]) for (const row of rows[name]) {
      assert.equal(row.outcome, "killed");
      assert.deepEqual(row.laws, ["price"]);
      assert.deepEqual([...new Set(row.evidence.map(e => e.file))], [file]);
    }
    for (const row of [...rows.idle, ...rows.strict]) {
      assert.equal(row.outcome, "unreached");
    }
    assert.match(summary, /No oracle runs line 3/);
    // A parameter default is not in a function body, so every file runs for it. It survives in each, and a survivor's
    // work is compared: once with the mutant, after three runs without it.
    assert.deepEqual([...new Set(rows.arrow.map(row => row.outcome))], ["unreached"]);
    assert.equal(rows.fallback.length, 1);
    const open = setup + 2 + 1 + 3;
    assert.equal(runs.b, open);
    assert.equal(runs.a, open + 2 * rows.total.length);
    assert.equal(runs.cart, open + 2 * rows["Cart.sum"].length);
  });

  test(runner + " keeps detections in code that function entry cannot see", t => {
    const { oracle, run } = project(t, runner);
    oracle("directive", { call: "strict()", expected: "() => 2" });
    oracle("default", { call: "fallback(n)", expected: "n => n * 3" });
    oracle("arrow", { call: "arrow(n)", expected: "n => n * 5" });
    const { results } = run("--only", "binary");
    const found = results.filter(row => row.outcome === "killed").map(row => names[row.line]);
    assert.deepEqual([...new Set(found)].sort(), ["arrow", "fallback", "strict"]);
  });

  test(runner + " runs the owners of a function before other files of the source", t => {
    const { oracle, run } = project(t, runner);
    oracle("a", { owns: ["price.ts#idle"] });
    oracle("z", { owns: ["price.ts#total"] });
    const { results } = run("--only", "binary");
    const total = results.find(row => names[row.line] === "total");
    assert.deepEqual([...new Set(total.evidence.map(e => e.file))], ["z.oracle.test.ts"]);
  });

  test(runner + " tries the files that a forced condition changes first, and still runs the others", t => {
    const { write, oracle, run } = project(t, runner);
    // The outer condition starts where the inner one does. No value of calls() changes, but forcing it drops the call.
    write("fee.ts", `let count = 0;
export const calls = () => ++count;
export function fee(n: number) {
  if (n > 2 ? n < 9 : false) return n * 2;
  return n;
}
export function counted() { if (calls()) return count; return 0; }
`);
    const load = 'import { fee, counted } from "./fee.ts";';
    const price = { owns: ["fee.ts"], load, call: "fee(n)", expected: "n => n > 2 ? n * 2 : n" };
    oracle("a", { ...price, histories: "[3, 4]" });
    oracle("b", { ...price, histories: "[1, 2]" });
    oracle("c", { ...price, histories: "[1]", call: "counted() > 0", expected: "() => true" });
    write("price.ts", source.replace("this === undefined ? 1 + 1 : 0", "2"));
    const { results, runs } = run("--source", "fee.ts", "--only", "condition");
    const found = results.filter(row => row.source === "fee.ts")
      .map(row => [row.original, row.replacement, row.outcome, ...new Set(row.evidence.map(e => e.file[0]))]);
    assert.deepEqual(found, [
      ["n > 2 ? n < 9 : false", "true", "killed", "b"],
      ["n > 2 ? n < 9 : false", "false", "killed", "a"],
      ["n > 2", "true", "killed", "b"],
      ["n > 2", "false", "killed", "a"],
      ["calls()", "true", "killed", "c"],
      ["calls()", "false", "killed", "c"],
    ]);
    // Each file runs twice for the two mutants it detects and never for another.
    const judged = Object.entries(runs).filter(([id]) => !id.startsWith("timing "));
    assert.deepEqual(Object.fromEntries(judged), { a: setup + 4, b: setup + 4, c: setup + 4 });
  });

  test(runner + " keeps detections when the test replaces fs functions", t => {
    const { oracle, run } = project(t, runner);
    oracle("quiet", { call: "quietly(() => total(n))", load: `
      import fs from "node:fs";
      function quietly(run) {
        const { appendFileSync, writeFileSync, openSync, writeSync } = fs;
        fs.appendFileSync = fs.writeFileSync = fs.openSync = fs.writeSync = () => 0;
        try { return run(); } finally { Object.assign(fs, { appendFileSync, writeFileSync, openSync, writeSync }); }
      }` });
    const { results } = run("--only", "binary");
    for (const row of results.filter(row => names[row.line] === "total")) assert.equal(row.outcome, "killed");
    assert.equal(results.find(row => names[row.line] === "idle").outcome, "unreached");
  });

  test(runner + " keeps detections in a function whose text runs in another realm", t => {
    const { oracle, run } = project(t, runner);
    oracle("realm", { call: "runInNewContext(`(${idle})(${n})`)", expected: "n => n * 7", load: 'import { runInNewContext } from "node:vm";' });
    const { results } = run("--only", "binary");
    assert.equal(results.find(row => names[row.line] === "idle").outcome, "killed");
  });

  test(runner + " does not call a mutant stuck when the machine has become slower", t => {
    const { write, oracle, run } = project(t, runner);
    // The first runs are fast. Every later one is slow, with or without the mutant.
    oracle("load", { load: `import { readFileSync } from "node:fs";
      if (readFileSync("runs.log", "utf8").split("\\n").length > 3) await new Promise(done => setTimeout(done, ${runner === "node" ? 3000 : 8000}));` });
    write("wrong.json", author("wrong", "twice(n) + 1", "twice(n) + 2"));
    const { results } = run("--mutants", "wrong.json", "--only", "authored:wrong", "--mutant-budget", "500");
    assert.deepEqual(results.map(row => row.outcome), ["killed"]);
  });

  test(runner + " allows for the time that counting evaluations adds", t => {
    const { write, oracle, run } = project(t, runner);
    write("price.ts", "export function total(n: number) { let sum = 0; for (let i = 0; i < n * 4000000; i++) sum = i % 7; return n * 2 + 1; }\n" +
      source.split("\n").slice(2).join("\n"));
    oracle("count", { work: "work: { ratio: 1.2 }," });
    write("more.json", author("more", "n * 4000000", "n * 5000000"));
    const { results } = run("--mutants", "more.json", "--only", "authored:more", "--mutant-budget", "1000");
    assert.deepEqual(results.map(row => [row.outcome, row.laws]), [["killed", ["work bound"]]]);
  });

  test(runner + " does not charge a slow law's own time to the mutant", t => {
    const { write, oracle, run } = project(t, runner);
    oracle("slow", { wait: 400 });
    write("wrong.json", author("wrong", "twice(n) + 1", "twice(n) + 2"));
    const { results } = run("--mutants", "wrong.json", "--only", "authored:wrong", "--mutant-budget", "300");
    assert.deepEqual(results.map(row => row.outcome), ["killed"]);
  });
}

for (const runner of ["node", "threads", "forks"]) {
  test(runner + " stops a mutant that never ends and names the law that was next", t => {
    const { cwd, write, oracle, run } = project(t, runner);
    oracle("quick", { call: "idle(n)", expected: "n => n * 7" });
    oracle("stuck.law");
    write("loop.json", author("loop", "return twice(n) + 1;", `
      process.getBuiltinModule("node:fs").appendFileSync("pids.log", process.pid + "\\n");
      while (true) globalThis.stuckMutant = 1;`));
    const { results: [row], summary } = run("--mutants", "loop.json", "--only", "authored:loop", "--hang-limit", "900000");
    assert.equal(row.outcome, "timeout");
    assert.equal(row.cause, "out of time");
    assert.match(row.replay, /stuck\.law/);
    assert.ok(summary.includes(row.replay));
    const bin = join(cwd, "node_modules/.bin");
    mkdirSync(bin, { recursive: true });
    write("node_modules/.bin/oracle-replay", `#!/bin/sh\nexec node ${resolve(base, "../../npm/oracle-replay.js")} "$@"\n`);
    execFileSync("chmod", ["+x", join(bin, "oracle-replay")]);
    const output = execFileSync("sh", ["-c", row.replay], { cwd, encoding: "utf8", timeout: 60000,
      env: { ...process.env, npm_config_user_agent: "", NODE_TEST_CONTEXT: undefined } });
    assert.match(output, runner === "node" ? /pass 1\b/ : /oracle-replay: passed: \d+ tests? in .*stuck\.law/);
    for (const pid of readFileSync(join(cwd, "pids.log"), "utf8").trim().split("\n")) {
      // A dead process keeps its number until its parent collects it, which the init of a container can do late.
      const collected = !existsSync(`/proc/${pid}/stat`) || / Z /.test(readFileSync(`/proc/${pid}/stat`, "utf8"));
      if (process.platform === "linux") assert.ok(collected, "a stopped run left a process behind");
      else assert.throws(() => process.kill(Number(pid), 0), { code: "ESRCH" }, "a stopped run left a process behind");
    }
  });
}

test("a process that a test leaves behind cannot hold the check open", t => {
  const { cwd, oracle, run } = project(t, "node");
  oracle("leak", { load: 'import { spawnSync } from "node:child_process"; spawnSync("sh", ["-c", "sleep 100 & echo $! >> pids.log"], { stdio: "inherit" });' });
  try {
    assert.ok(run("--no-mutants", "--hang-limit", "5000").ms < 90000);
  } finally {
    for (const pid of readFileSync(join(cwd, "pids.log"), "utf8").trim().split("\n")) process.kill(Number(pid));
  }
});

for (const pool of ["forks", "vmThreads"]) test("vitest keeps detections in a function that only globalSetup enters, in " + pool, t => {
  const { write, oracle, run } = project(t, "config");
  write("setup.ts", 'import { idle } from "./price.ts";\nexport default ({ provide }) => { provide("fee", idle(1)); };');
  write("config/vitest.config.mjs", `export default {test:{include:["*.oracle.test.ts"],globalSetup:["./setup.ts"],pool:"${pool}"}}`);
  oracle("setup", { call: 'total(n) + inject("fee")', expected: "n => n * 2 + 8", load: 'import { inject } from "vitest";' });
  const { results } = run("--only", "binary");
  for (const name of ["idle", "total"]) assert.equal(results.find(row => names[row.line] === name).outcome, "killed", name);
});

test("a machine that has become slower does not use up the mutant's time in earlier files", t => {
  const { write, oracle, run } = project(t, "node");
  // Every file takes three seconds longer after its two baseline runs. Only the last one detects the mutant.
  const slow = id => `import { readFileSync } from "node:fs";
    if (readFileSync("runs.log", "utf8").split("\\n").filter(line => line === "${id}").length > 2) await new Promise(done => setTimeout(done, 3000));`;
  for (const id of ["a", "b", "c"]) oracle(id, { load: slow(id) });
  oracle("z", { load: slow("z"), call: "arrow(n)", expected: "n => n * 5" });
  write("late.json", author("late", "n * 5", "(globalThis.waited ??= Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 6000), n * 5 + 1)"));
  const { results } = run("--mutants", "late.json", "--only", "authored:late", "--mutant-budget", "8000");
  assert.deepEqual(results.map(row => row.outcome), ["killed"]);
});
