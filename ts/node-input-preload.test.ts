import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";

type Entry = { kind: string; path?: string; digest?: string; pid: number; thread: number };

function fixture(t: TestContext) {
  const directory = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-input-capture-")));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const logs = join(directory, "out");
  mkdirSync(logs);
  const journal = join(logs, "node-inputs.ndjson");
  writeFileSync(journal, "");
  const put = (name: string, contents: string) => writeFileSync(join(directory, name), contents);
  const run = (source: string) => {
    put("entry.mjs", source);
    const preload = `--import=${new URL("./node-input-preload.ts", import.meta.url).href}`;
    const child = spawnSync(process.execPath, ["entry.mjs"], {
      cwd: directory,
      env: { ...process.env, NODE_OPTIONS: preload, TENKEI_ORACLE_NODE_INPUTS_FILE: journal },
      encoding: "utf8", timeout: 8000,
    });
    assert.ifError(child.error);
    assert.equal(child.status, 0, child.stderr);
    const entries: Entry[] = readFileSync(journal, "utf8").trim().split("\n").map((line) => JSON.parse(line));
    return { entries, pid: child.pid };
  };
  return { directory, journal, put, run };
}

const sha = (text: string) => createHash("sha256").update(text).digest("hex");

test("Node reads capture raw content, ESM files, missing paths and ordered writes", (t) => {
  const { directory, put, run } = fixture(t);
  put("module.mjs", "export default 'module';");
  put("seed.txt", "old");
  put("out/transient.txt", "not an input");
  const { entries, pid } = run(`
    import assert from "node:assert/strict";
    import { promisify } from "node:util";
    import { appendFileSync, readFile, readFileSync, writeFileSync } from "node:fs";
    import { readFile as readPromise, writeFile } from "node:fs/promises";
    import marker from "./module.mjs";
    assert.equal(marker, "module");
    assert.equal(readFileSync(new URL("./seed.txt", import.meta.url), "utf8"), "old");
    assert.equal(await promisify(readFile)(Buffer.from("seed.txt"), "utf8"), "old");
    assert.equal(await readPromise("seed.txt", "utf8"), "old");
    assert.equal(readFileSync("out/transient.txt", "utf8"), "not an input");
    assert.throws(() => readFileSync("missing.txt"), { code: "ENOENT" });
    assert.throws(() => writeFileSync("seed.txt", "not written", { flag: "wx" }), { code: "EEXIST" });
    writeFileSync("barrier.txt", "after failed write");
    appendFileSync("seed.txt", "-appended");
    await writeFile("new.txt", "new");
    writeFileSync("seed.txt", "-inherited", Object.create({ flag: "a" }));
    assert.equal(await readPromise("seed.txt", "utf8"), "old-appended-inherited");
    assert.equal(await readPromise("new.txt", "utf8"), "new");
  `);
  assert.deepEqual(entries[0], { kind: "begin", pid, thread: 0 });
  assert.deepEqual(entries.at(-1), { kind: "end", pid, thread: 0 });
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), false);
  assert.ok(entries.some(({ kind, path, digest }) => kind === "read" &&
    path === join(directory, "module.mjs") && digest === sha("export default 'module';")));
  assert.ok(entries.some(({ kind, path, digest }) => kind === "read" &&
    path === join(directory, "missing.txt") && digest === "missing"));
  assert.ok(entries.every(({ path }) => path !== join(directory, "out", "transient.txt")));
  const barrier = entries.findIndex(({ path }) => path === join(directory, "barrier.txt"));
  const seed = (entry: Entry) => entry.path === join(directory, "seed.txt");
  assert.deepEqual(entries.slice(0, barrier).filter(seed).map(({ digest }) => digest), [sha("old"), sha("old"), sha("old")]);
  const after = entries.slice(barrier).filter(seed);
  const firstWrite = after.findIndex(({ kind }) => kind === "write");
  assert.ok(firstWrite > 0);
  assert.equal(after[0].digest, sha("old"));
  assert.ok(after.slice(firstWrite + 1).some(({ digest }) => digest === sha("old-appended")));
  assert.equal(after.at(-1)?.digest, sha("old-appended-inherited"));
  assert.deepEqual(entries.filter(({ path }) => path === join(directory, "new.txt")).map(({ kind }) => kind),
    ["write", "read"]);
});

test("ordinary children and empty-environment eval Workers append to the same journal", (t) => {
  const { directory, put, run } = fixture(t);
  put("worker.txt", "worker input");
  put("child.txt", "child input");
  put("child.mjs", 'import { readFileSync } from "node:fs"; readFileSync("child.txt");');
  const { entries, pid } = run(`
    import assert from "node:assert/strict";
    import { execFileSync } from "node:child_process";
    import { once } from "node:events";
    import { Worker } from "node:worker_threads";
    execFileSync(process.execPath, ["child.mjs"]);
    const workerSource = \`
      const assert = require("node:assert/strict");
      const { parentPort, workerData } = require("node:worker_threads");
      assert.equal(process.env.TENKEI_ORACLE_NODE_INPUTS_FILE, undefined);
      assert.equal(require("node:fs").readFileSync("worker.txt", "utf8"), "worker input");
      parentPort.postMessage(workerData);
    \`;
    const options = Object.create({ eval: true, env: {}, execArgv: [] });
    Object.defineProperty(options, "workerData", { value: 41 });
    Object.defineProperty(options, "unrelated", { enumerable: true, get() { throw Error("unused option"); } });
    const worker = new Worker(workerSource, options);
    const [[value], [code]] = await Promise.all([once(worker, "message"), once(worker, "exit")]);
    assert.equal(value, 41);
    assert.equal(code, 0);
  `);
  const worker = entries.find(({ kind, path }) => kind === "read" && path === join(directory, "worker.txt"));
  const child = entries.find(({ kind, path }) => kind === "read" && path === join(directory, "child.txt"));
  assert.equal(worker?.pid, pid);
  assert.ok(worker && worker.thread > 0);
  assert.ok(child && child.pid !== pid && child.thread === 0);
  assert.ok([worker, child].every((input) => entries.some(({ kind, pid, thread }) =>
    kind === "end" && pid === input.pid && thread === input.thread)));
});

test("opaque file descriptors preserve read behavior and flag incomplete evidence", (t) => {
  const { put, run } = fixture(t);
  put("seed.txt", "input");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { closeSync, openSync, readFileSync } from "node:fs";
    const fd = openSync("seed.txt", "r");
    try { assert.equal(readFileSync(fd, "utf8"), "input"); } finally { closeSync(fd); }
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
});

test("a later exit listener cannot write into a descriptor reused after journal closure", (t) => {
  const { directory, journal, put, run } = fixture(t);
  put("seed.txt", "input");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { closeSync, openSync, readFileSync, writeSync } from "node:fs";
    process.on("exit", () => {
      const output = openSync("late.txt", "w");
      try {
        assert.equal(readFileSync("seed.txt", "utf8"), "input");
        writeSync(output, "application output");
      } finally {
        closeSync(output);
      }
    });
  `);
  assert.equal(readFileSync(join(directory, "late.txt"), "utf8"), "application output");
  assert.equal(entries.at(-1)?.kind, "end");
  assert.equal(existsSync(journal + ".lost"), true);
});
