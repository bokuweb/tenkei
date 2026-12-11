import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";

type Entry = { kind: string; path?: string; source?: string; digest?: string; exclude?: string; pid: number; thread: number };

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

test("stat, lstat and directory APIs record comparable inputs without changing their results", (t) => {
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "tree", "nested"), { recursive: true });
  put("source.txt", "text");
  put("tree/nested/deep.txt", "nested input");
  put("tree/surface.txt", "surface input");
  put("out/ephemeral.txt", "runner output");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { lstat, opendir, opendirSync, readdir, readdirSync, stat, statSync } from "node:fs";
    import * as promises from "node:fs/promises";
    import { promisify } from "node:util";

    assert.equal(statSync("source.txt").size, 4);
    assert.equal((await promisify(stat)("source.txt", { bigint: true })).size, 4n);
    assert.equal((await promises.lstat("source.txt")).isFile(), true);
    assert.equal((await promisify(lstat)("tree")).isDirectory(), true);
    assert.equal(statSync("absent", { throwIfNoEntry: false }), undefined);
    assert.deepEqual(readdirSync(process.cwd()).sort(), ["entry.mjs", "out", "source.txt", "tree"]);
    assert.deepEqual((await promisify(readdir)("tree", { encoding: "buffer" })).map(String).sort(), ["nested", "surface.txt"]);
    const recursive = Object.create({ recursive: true, withFileTypes: true });
    assert.deepEqual((await promises.readdir("tree", recursive)).map((entry) => entry.name).sort(),
      ["deep.txt", "nested", "surface.txt"]);

    const syncDirectory = opendirSync("tree");
    assert.ok(syncDirectory.readSync());
    syncDirectory.closeSync();
    const callbackDirectory = await promisify(opendir)("tree");
    await callbackDirectory.close();
    const promiseDirectory = await promises.opendir("tree", { recursive: true });
    const names = [];
    for await (const entry of promiseDirectory) names.push(entry.name);
    assert.deepEqual(names.sort(), ["deep.txt", "nested", "surface.txt"]);
    assert.throws(() => readdirSync("source.txt"), { code: "ENOTDIR" });
    await assert.rejects(promises.readdir("absent"), { code: "ENOENT" });
  `);
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), false);
  const find = (name: string, source: string) => entries.find((entry) =>
    entry.kind === "read" && entry.path === join(directory, name) && entry.source === source);
  const mode = process.platform === "win32" ? 0 : statSync(join(directory, "source.txt")).mode;
  assert.equal(find("source.txt", "stat")?.digest, sha(["file", mode, 4, sha("text")].join("\0")));
  assert.equal(find("source.txt", "lstat")?.digest, find("source.txt", "stat")?.digest);
  assert.equal(find("tree", "lstat")?.digest, sha("directory"));
  assert.equal(find("absent", "stat")?.digest, "missing");
  assert.equal(find("source.txt", "dir")?.digest, "not_directory");
  assert.equal(find("absent", "dir")?.digest, "missing");
  assert.equal(find("", "dir")?.digest, sha("entry.mjs\0f\0source.txt\0f\0tree\0d\0"));
  assert.equal(find("", "dir")?.exclude, join(directory, "out"));
  assert.equal(find("tree", "dir")?.digest, sha("nested\0d\0surface.txt\0f\0"));
  assert.equal(find("tree", "dirs")?.digest, sha("nested\0d\0nested/deep.txt\0f\0surface.txt\0f\0"));
  assert.equal(entries.filter((entry) => entry.path === join(directory, "tree") && entry.source === "dir").length, 3);
  assert.equal(entries.filter((entry) => entry.path === join(directory, "tree") && entry.source === "dirs").length, 2);
});

test("recursive directory inspection preserves symbolic links and rejects untracked link traversal", (t) => {
  if (process.platform === "win32") {
    t.skip("symlink creation can require Windows developer mode");
    return;
  }
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "tree"));
  mkdirSync(join(directory, "external"));
  put("external/member.txt", "outside listing");
  symlinkSync("../external", join(directory, "tree", "alias"), "dir");
  symlinkSync("../out", join(directory, "tree", "output"), "dir");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { lstatSync, opendirSync, readdirSync, statSync } from "node:fs";
    import { opendir } from "node:fs/promises";
    assert.equal(lstatSync("tree/alias").isSymbolicLink(), true);
    assert.equal(lstatSync("tree/output").isSymbolicLink(), true);
    assert.equal(statSync("tree/alias").isDirectory(), true);
    const recursively = { recursive: true, withFileTypes: true };
    assert.equal(readdirSync("tree", recursively).some((entry) => entry.name === "alias" && entry.isSymbolicLink()), true);
    const directory = opendirSync("tree", recursively);
    const output = [];
    try {
      for (let entry = directory.readSync(); entry; entry = directory.readSync()) output.push(entry.name);
    } finally {
      directory.closeSync();
    }
    assert.deepEqual(output.sort(), ["alias", "output"]);
    const asyncOutput = [];
    for await (const entry of await opendir("tree", recursively)) asyncOutput.push(entry.name);
    assert.deepEqual(asyncOutput.sort(), ["alias", "output"]);
    const names = readdirSync("tree", { recursive: true });
    assert.ok(names.includes("alias/member.txt"));
  `);
  const alias = entries.find((entry) => entry.path === join(directory, "tree", "alias") && entry.source === "lstat");
  const output = entries.find((entry) => entry.path === join(directory, "tree", "output") && entry.source === "lstat");
  assert.equal(alias?.digest, sha("link\0../external"));
  assert.equal(output?.digest, sha("link\0../out"));
  const recursive = entries.filter((entry) => entry.path === join(directory, "tree") && entry.source === "dirs");
  assert.equal(recursive.length, 2);
  assert.ok(recursive.every(({ digest }) => digest === sha("alias\0l\0output\0l\0")));
  assert.equal(entries.filter(({ kind }) => kind === "incomplete").length, 1);
});

test("directory and metadata records distinguish sockets from ordinary files", (t) => {
  if (process.platform === "win32") {
    t.skip("Windows domain socket paths use named pipes");
    return;
  }
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "tree"));
  put("tree/member.txt", "regular file");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { readdirSync, statSync } from "node:fs";
    import { createServer } from "node:net";
    const server = createServer().listen("tree/service.sock");
    await once(server, "listening");
    try {
      assert.equal(statSync("tree/service.sock").isSocket(), true);
      assert.deepEqual(readdirSync("tree", { withFileTypes: true }).map((entry) => entry.isSocket()), [false, true]);
    } finally {
      const close = once(server, "close");
      server.close();
      await close;
    }
  `);
  const metadata = entries.find((entry) =>
    entry.path === join(directory, "tree", "service.sock") && entry.source === "stat");
  const listing = entries.find((entry) => entry.path === join(directory, "tree") && entry.source === "dir");
  assert.equal(metadata?.digest, sha("socket"));
  assert.equal(listing?.digest, sha("member.txt\0f\0service.sock\0s\0"));
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), false);
});

test("recursive reads containing parent components leave the journal incomplete", (t) => {
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "tree", "level"), { recursive: true });
  put("tree/level/value.txt", "nested");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { opendirSync, readdirSync } from "node:fs";
    const requested = "tree/level/../.";
    const names = readdirSync(requested, { recursive: true, withFileTypes: true });
    assert.ok(names.some((entry) => entry.name === "value.txt"));
    const directory = opendirSync(requested, { recursive: true });
    try {
      const names = [];
      for (let entry = directory.readSync(); entry; entry = directory.readSync()) names.push(entry.name);
      assert.ok(names.includes("value.txt"));
    } finally {
      directory.closeSync();
    }
  `);
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), true);
  assert.equal(entries.some(({ source }) => source === "dirs"), false);
});
