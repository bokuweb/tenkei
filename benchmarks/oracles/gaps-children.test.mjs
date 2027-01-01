// What a test starts runs the mutant too, and a stored result knows what it read.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const cli = resolve(import.meta.dirname, "../../npm/cli.js");
const runners = { node: ["oracles.js", []], threads: ["vitest.js", ["--pool", "threads"]], forks: ["vitest.js", ["--pool", "forks"]] };

const imports = `import * as cp from "node:child_process"; import { once } from "node:events"; import { createRequire } from "node:module";
  import { promisify } from "node:util"; import { Worker } from "node:worker_threads";
  const node = process.execPath;
  // Under load both events can come in one turn.
  const message = async child => { const [[value]] = await Promise.all([once(child, "message"), once(child, "exit")]); return value; };`;
/** Every way to start Node that a driver can use. Each one reaches its own source. */
const ways = {
  spawnSync: 'Number(cp.spawnSync(node, ["print.js", "spawnSync", n]).stdout)',
  execFileSync: 'Number(cp.execFileSync(node, ["print.js", "execFileSync", n], { env: {} }))',
  execSync: 'Number(cp.execSync(`"${node}" print.js execSync ${n}`))',
  promisified: 'Number((await promisify(cp.execFile)(node, ["print.js", "promisified", n])).stdout)',
  exec: 'Number((await promisify(cp.exec)(`"${node}" print.js exec ${n}`)).stdout)',
  fork: 'await message(cp.fork("print.js", ["fork", n], { execArgv: [] }))',
  grandchild: 'Number(cp.execFileSync(node, ["-e", `process.stdout.write(require("child_process").execFileSync(process.execPath, ["print.js", "grandchild", "${n}"]))`]))',
  worker: 'await message(new Worker(new URL("./post.js", import.meta.url), { workerData: ["worker", n] }))',
  plainWorker: 'await message(new Worker("./post.js", { workerData: ["plainWorker", n], execArgv: [], env: {} }))',
  evalWorker: 'await message(new Worker(`const w = require("worker_threads"); import("./sources/evalWorker.js").then(m => w.parentPort.postMessage(m.total(${n})))`, { eval: true }))',
  workerOfChild: 'Number(cp.execFileSync(node, ["-e", `new (require("worker_threads").Worker)("./post.js", { workerData: ["workerOfChild", ${n}], execArgv: [] }).on("message", v => process.stdout.write(String(v)))`]))',
  required: 'createRequire(import.meta.url)("./sources/required.js").total(n)',
};

function project(t, entry, names, prelude = "") {
  const root = mkdtempSync(join(import.meta.dirname, "children-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (name, text) => {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  };
  write(".git/HEAD", "ref: refs/heads/main");
  write("package.json", '{"name":"shop","private":true,"type":"module"}');
  write("vitest.config.mjs", 'export default { test: { include: ["*.oracle.test.js"] } }');
  write("print.js", `const [name, n] = process.argv.slice(2); const { total } = await import("./sources/" + name + ".js");
    if (process.send) { process.send(total(Number(n))); process.disconnect(); } else process.stdout.write(String(total(Number(n))));`);
  write("post.js", `import { parentPort, workerData } from "node:worker_threads"; const [name, n] = workerData;
    const { total } = await import("./sources/" + name + ".js"); parentPort.postMessage(total(n));`);
  for (const name of names) {
    write(`sources/${name}.js`, `export const total = n => { ${prelude} return n * 2 + 1; };`);
    write(name + ".oracle.test.js", `import { oracleProperty, pass, differs } from "../../../npm/dist/npm/${entry}"; ${imports}
      oracleProperty({ id: "${name}", owns: ["sources/${name}.js"], law: { statement: "Charge", authority: "catalog", limits: "one line" },
        histories: [2, 3], model: n => n * 2 + 1, async driver(n, observe) { observe("total", ${ways[name]}); },
        check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; } });`);
  }
  return { root, write, run(options, variables = {}) {
    const child = spawnSync(process.execPath, [cli, "oracle-gaps", "--seed", "42", "--only", "binary", ...options], {
      cwd: root, encoding: "utf8", timeout: 120000,
      env: { ...process.env, NODE_TEST_CONTEXT: undefined, XDG_CACHE_HOME: join(root, "node_modules/.vite/vitest"), ...variables } });
    assert.equal(child.status, 0, child.stdout + child.stderr);
    const { evidence, results } = JSON.parse(readFileSync(join(root, "gaps/results.json"), "utf8"));
    const outcomes = Object.fromEntries(names.map(name => [name, [...new Set(results.filter(row => row.source === `sources/${name}.js`).map(row => row.outcome))].join()]));
    return { ran: evidence.ran, reused: evidence.reused, outcomes };
  } };
}

for (const [runner, [entry, options]] of Object.entries(runners)) {
  test(runner + " detects a mutant in every process and worker that a test starts", t => {
    const names = Object.keys(ways);
    const { outcomes } = project(t, entry, names).run([...options, "--no-store"]);
    assert.deepEqual(outcomes, Object.fromEntries(names.map(name => [name, "killed"])));
  });

  test(runner + " reuses a result until something changes that a child read", t => {
    const names = ["execFileSync", "fork", "worker"];
    const { write, run } = project(t, entry, names, 'if (["off"].includes(process.env.REGION)) return 0; if (process.getBuiltinModule("fs").existsSync("off")) return 0;');
    const env = { REGION: "on", OTHER: "1" };
    assert.deepEqual(run(options, env).ran, 6);
    write("README.md", "1");
    write("node_modules/unused/index.js", "1");
    assert.deepEqual(run(options, { ...env, OTHER: "2" }).reused, 6);
    // The driver gives this child an empty environment, so it reads no region.
    assert.equal(run(options, { ...env, REGION: "west" }).ran >= 4, true);
    write("off.js", "1");
    assert.equal(run(options, env).reused, 6);
    write("sources/worker.js", 'export const total = n => { return n * 2 + 1; };');
    const { ran, reused } = run(options, env);
    assert.deepEqual([ran, reused], [2, 4]);
  });
}
