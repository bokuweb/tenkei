import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";

const cli = resolve(import.meta.dirname, "../../npm/cli.js");
const runners = { node: ["oracles.js", []], threads: ["vitest.js", ["--pool", "threads"]], forks: ["vitest.js", ["--pool", "forks"]] };

/** A repository with two modules, each judged by its own oracle. `prelude` runs in the price test. */
function project(t, entry, prelude = "") {
  const root = mkdtempSync(join(import.meta.dirname, "reads-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (name, text) => {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), text);
  };
  const oracle = (name, imports, body) => `
    import { oracleProperty, pass, differs } from "../../../npm/dist/npm/${entry}";
    import { total } from "./${name}";
    ${imports}
    oracleProperty({
      id: "${name}", owns: ["${name}.js"], law: { statement: "Charge the price", authority: "catalog", limits: "one line" },
      histories: [2, 3], model: n => n * 2 + 1,
      driver(n, observe) { observe("total", total(n)); },
      check(_, trace, expected) { ${body} return differs("total", import.meta.filename, trace[0].value, expected) ?? pass; },
    });`.replace(`"./${name}"`, `"./${name}.js"`);
  write(".git/HEAD", "ref: refs/heads/main");
  write("package.json", '{"name":"shop","private":true,"type":"module"}');
  write("vitest.config.mjs", 'export default { test: { include: ["*.oracle.test.js"] } }');
  write("price.js", "export const total = n => { return n * 2 + 1; };");
  write("stock.js", "export const total = n => { return n * 2 + 1; };");
  write("data/rules.txt", "strict");
  write("README.md", "1");
  write("unread.js", "export {};");
  write("price.oracle.test.js", oracle("price", `import { existsSync, readdirSync } from "node:fs"; import { readFile } from "node:fs/promises"; ${prelude}`,
    'if (rules !== "strict" || existsSync("off") || readdirSync("data").length > 1) return pass;'));
  write("price.oracle.test.js", readFileSync(join(root, "price.oracle.test.js"), "utf8").replace("oracleProperty({", 'const rules = await readFile("data/rules.txt", "utf8");\n    oracleProperty({'));
  write("stock.oracle.test.js", oracle("stock", "", ""));
  const run = options => (...args) => {
    const child = spawnSync(process.execPath, [cli, "oracle-gaps", "--source", "price.js,stock.js", "--seed", "42", "--only", "binary", ...options, ...args], {
      cwd: root, encoding: "utf8", timeout: 120000,
      env: { ...process.env, NODE_TEST_CONTEXT: undefined, XDG_CACHE_HOME: join(root, "node_modules/.vite/vitest") } });
    assert.equal(child.status, 0, child.stdout + child.stderr);
    const { evidence, results } = JSON.parse(readFileSync(join(root, "gaps/results.json"), "utf8"));
    const outcome = file => [...new Set(results.filter(row => row.source === file).map(row => row.outcome))].join();
    return { ran: evidence.ran, reused: evidence.reused, price: outcome("price.js"), stock: outcome("stock.js") };
  };
  return { root, write, run };
}

for (const [runner, [entry, options]] of Object.entries(runners)) {
  test(runner + " runs a mutant again only after a change to something its runs read", { concurrency: true }, t => {
    const { root, write, run } = project(t, entry);
    const check = run([...options, "--store"]);
    const both = { price: "killed", stock: "killed" };
    assert.deepEqual(check(), { ran: 4, reused: 0, ...both });
    write("README.md", "2");
    write("unread.js", "export const x = 1;");
    write("docs/new.md", "1");
    write("src/added.js", "export {};");
    write(".git/HEAD", "ref: refs/heads/next");
    assert.deepEqual(check(), { ran: 0, reused: 4, ...both });
    // Only the price test reads these. Each one turns its law off.
    write("data/rules.txt", "lax");
    assert.deepEqual(check(), { ran: 2, reused: 2, price: "survived", stock: "killed" });
    write("data/rules.txt", "strict");
    assert.deepEqual(check(), { ran: 0, reused: 4, ...both });
    write("off", "");
    assert.deepEqual(check(), { ran: 2, reused: 2, price: "survived", stock: "killed" });
    rmSync(join(root, "off"));
    write("data/more.txt", "");
    assert.deepEqual(check(), { ran: 2, reused: 2, price: "survived", stock: "killed" });
    rmSync(join(root, "data/more.txt"));
    assert.deepEqual(check(), { ran: 0, reused: 4, ...both });
  });
}

const hidden = {
  "another program": 'import { execFile } from "node:child_process"; import { promisify } from "node:util"; await promisify(execFile)("git", ["--version"]);',
  "a shell": 'import { execSync } from "node:child_process"; execSync("exit 0");',
  "a worker with a shared environment": 'import { Worker, SHARE_ENV } from "node:worker_threads"; await new Promise(done => new Worker("0", { eval: true, env: SHARE_ENV }).once("exit", done));',
  "a process that it leaves behind": 'import { spawn } from "node:child_process"; spawn(process.execPath, ["-e", "setTimeout(() => {}, 9000)"], { detached: true, stdio: "ignore" }).unref();',
  "a native database": 'import "node:sqlite";',
};
for (const [name, prelude] of Object.entries(hidden)) {
  test(`a test that uses ${name} depends on every file`, { concurrency: true }, t => {
    const { write, run } = project(t, "oracles.js", prelude);
    const check = run(["--store"]);
    check();
    assert.equal(check().reused, 4);
    write("README.md", "2");
    const { ran, reused } = check();
    assert.deepEqual([ran, reused], [2, 2]);
  });
}

const strace = spawnSync("strace", ["-V"]).status === 0;
const read = `
  const require = createRequire(import.meta.url);
  const root = new URL("./", import.meta.url).pathname;
  async function readAll() {
    readFileSync(root + "data/a.txt");
    fs.readFileSync(Buffer.from(root + "data/b.txt"));
    await readFile(new URL("./data/c.txt", import.meta.url));
    const handle = await open(root + "data/d.txt");
    await handle.close();
    const stream = createReadStream(root + "data/e.txt");
    stream.resume();
    await once(stream, "close");
    closeSync(openSync("data/f.txt", "r"));
    process.getBuiltinModule("fs").readFileSync(root + "data/g.txt");
    require("fs").statSync(root + "data/h.txt");
    readFileSync(root + "link.txt");
    globSync("globbed/*", { cwd: root });
    fs.readdirSync(root + "listed");
    require("./common");
    await import("./late.js");
    await import("./missing.js").catch(() => {});
  }`;
const imports = `import fs, { readFileSync, createReadStream, globSync, openSync, closeSync } from "node:fs";
  import { readFile, open } from "node:fs/promises";
  import { createRequire } from "node:module";
  import { once } from "node:events";`;

for (const runner of Object.keys(runners)) {
  test(runner + " records every file of the project that the operating system sees it open", { concurrency: true, skip: !strace && "strace is not installed" }, t => {
    const root = mkdtempSync(join(import.meta.dirname, "reads-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const files = {
      "package.json": '{"private":true,"type":"module","imports":{"#hash":"./hash.js"}}',
      "vitest.config.ts": 'import { include } from "./conf/shared"; export default { test: { include: [include], setupFiles: ["./conf/setup.ts"], globalSetup: ["./conf/global.ts"] } };',
      "conf/shared.ts": 'export { include } from "./deep";', "conf/deep.ts": 'export const include = "all.test.ts";',
      "conf/setup.ts": 'import "./beside";', "conf/beside.ts": "export {};",
      "conf/global.ts": 'import "./started"; export default () => {};', "conf/started.ts": "export {};",
      "hash.js": "export {};", "late.js": "export {};", "lib/index.ts": "export {};", "raw.txt": "raw",
      "common/package.json": '{"type":"commonjs"}', "common/index.js": 'module.exports = require("./sub");', "common/sub.js": "module.exports = 1;",
      "globbed/one.md": "", "listed/one.md": "",
      ...Object.fromEntries([..."abcdefghi"].map(name => [`data/${name}.txt`, name])),
      "all.mjs": `${imports}\nimport test from "node:test"; import "#hash"; import "./lib/index.ts"; ${read}\ntest("all", async t => { await readAll(); t.assert.snapshot(1); });`,
      "all.mjs.snapshot": "exports[`all 1`] = `\n1\n`;\n",
      "all.test.ts": `${imports}\nimport { test, expect } from "vitest"; import "#hash"; import "./lib"; import "./raw.txt?raw"; ${read}\ntest("all", async () => { await readAll(); expect(1).toMatchSnapshot(); });`,
      "__snapshots__/all.test.ts.snap": "// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html\n\nexports[`all 1`] = `1`;\n",
    };
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, name)), { recursive: true });
      writeFileSync(join(root, name), text);
    }
    symlinkSync("data/i.txt", join(root, "link.txt"));
    const logs = mkdtempSync(join(tmpdir(), "tenkei-strace-"));
    t.after(() => rmSync(logs, { recursive: true, force: true }));
    const [log, calls, events] = ["reads", "calls", "events"].map(name => join(logs, name));
    const npm = resolve(import.meta.dirname, "../../npm/dist/npm");
    const host = join(logs, "host.mjs");
    writeFileSync(host, `import { spawn } from "node:child_process";
      const host = spawn(process.execPath, ["--import", ${JSON.stringify(join(npm, "gap-reads.js"))}, ${JSON.stringify(join(npm, "gap-vitest.js"))}, "", "${runner}"], { stdio: ["ignore", 2, 2, "ipc"] });
      host.on("message", ({ done, passed }) => {
        if (!done) return;
        process.exitCode = passed ? 0 : 1;
        host.disconnect();
      });
      host.send({ id: 1, env: {}, file: ${JSON.stringify(join(root, "all.test.ts"))}, project: "" });`);
    const args = runner === "node" ? ["--test", "--test-isolation=none", "--require", join(npm, "gap-preload.js"), "all.mjs"] : [host];
    const child = spawnSync("strace", ["-f", "-qq", "-s", "4096", "-e", "trace=%file", "-o", calls, process.execPath, ...args], {
      cwd: root, encoding: "utf8", timeout: 60000,
      env: { ...process.env, NODE_TEST_CONTEXT: undefined, TENKEI_READS: log, TENKEI_ORACLE_EVENTS: events, TENKEI_ORDINARY: "true", TENKEI_ORACLE_TEST_TIMEOUT: "20000" } });
    assert.equal(child.status, 0, child.stdout + child.stderr);
    const rows = readFileSync(log, "utf8").trim().split("\n").map(line => JSON.parse(line));
    assert.deepEqual(rows.filter(([kind]) => kind === "opaque"), []);
    const recorded = new Set(rows.filter(([kind]) => ["path", "list", "module"].includes(kind)).flatMap(([kind, path]) =>
      [path, ...(kind === "module" ? [path + ".snapshot", path + ".map"] : []), ...(existsSync(path) ? [realpathSync(path)] : [])]));
    const opened = new Set(Array.from(readFileSync(calls, "utf8").matchAll(/\w+\((?:AT_FDCWD, )?"([^"]+)"/g), match => resolve(root, match[1])));
    // The store always compares package.json and node_modules, and reads names of directories from its own walk.
    const missed = [...opened].filter(path => path.startsWith(root + "/") && statSync(path, { throwIfNoEntry: false })?.isFile() &&
      !path.includes("/node_modules/") && !path.endsWith("/package.json") && !recorded.has(path));
    assert.deepEqual(missed, []);
    for (const name of ["data/a.txt", "link.txt", "late.js", "common/sub.js"]) assert.ok(opened.has(join(root, name)), name);
  });
}
