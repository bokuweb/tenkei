import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { type TestContext } from "node:test";

type Entry = {
  kind: string;
  path?: string;
  source?: string;
  digest?: string;
  exclude?: string;
  name?: string;
  ignored?: string[];
  exact?: boolean;
  pid: number;
  thread: number;
};

function fixture(t: TestContext) {
  const directory = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-input-capture-")));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const logs = join(directory, "out");
  mkdirSync(logs);
  const journal = join(logs, "node-inputs.ndjson");
  writeFileSync(journal, "");
  const put = (name: string, contents: string) => writeFileSync(join(directory, name), contents);
  const run = (source: string, environment: NodeJS.ProcessEnv = {}) => {
    put("entry.mjs", source);
    const preload = `--import=${new URL("./node-input-preload.ts", import.meta.url).href}`;
    const child = spawnSync(process.execPath, ["entry.mjs"], {
      cwd: directory,
      env: { ...process.env, ...environment, NODE_OPTIONS: preload, TENKEI_ORACLE_NODE_INPUTS_FILE: journal },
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
      (async () => {
        let text = "";
        for await (const chunk of require("node:fs").createReadStream("worker.txt", { encoding: "utf8" })) text += chunk;
        assert.equal(text, "worker input");
        parentPort.postMessage(workerData);
      })().catch((error) => { throw error; });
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
  assert.equal(worker.digest, sha("worker input"));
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


test("environment lookups and enumeration record digests while retaining native writes", (t) => {
  const { journal, run } = fixture(t);
  const privateValue = "test-only value ∆";
  const { entries, pid } = run(`
    import assert from "node:assert/strict";
    import { env } from "node:process";
    assert.equal(env, process.env);
    assert.equal(env.TENKEI_ENV_LOOKUP, "test-only value ∆");
    assert.equal("TENKEI_ENV_HAS" in process.env, true);
    assert.equal(Object.getOwnPropertyDescriptor(env, "TENKEI_ENV_DESCRIPTOR").value, "descriptor");
    assert.equal(process.env.TENKEI_ENV_MISSING, undefined);
    assert.equal(process.env.TENKEI_ORACLE_BUT_USER_OWNED, "tracked");
    assert.equal(process.env.TENKEI_ORACLE_ACTIVE_MUTATION, "runner-controlled");
    const derived = Object.create(env);
    derived.TENKEI_ENV_LOOKUP = "shadow";
    assert.equal(Object.hasOwn(derived, "TENKEI_ENV_LOOKUP"), true);
    assert.equal(derived.TENKEI_ENV_LOOKUP, "shadow");
    assert.equal(env.TENKEI_ENV_LOOKUP, "test-only value ∆");

    env.TENKEI_ENV_LOOKUP = 42;
    assert.equal(env.TENKEI_ENV_LOOKUP, "42");
    env.TENKEI_ENV_LOCAL = "temporary";
    assert.equal(env.TENKEI_ENV_LOCAL, "temporary");
    delete env.TENKEI_ENV_REMOVE;
    assert.equal("TENKEI_ENV_REMOVE" in env, false);
    Object.defineProperty(env, "TENKEI_ENV_DEFINED", {
      value: 14, enumerable: true, configurable: true, writable: true,
    });
    assert.equal(env.TENKEI_ENV_DEFINED, "14");
    assert.throws(() => Object.defineProperty(env, "TENKEI_ENV_DEFINE_FAILED", { value: "failed" }));
    assert.equal(env.TENKEI_ENV_DEFINE_FAILED, "before");
    assert.ok(Object.keys(env).includes("TENKEI_ENV_EMPTY"));
    Reflect.ownKeys(env);
  `, {
    TENKEI_ENV_LOOKUP: privateValue,
    TENKEI_ENV_HAS: "",
    TENKEI_ENV_DESCRIPTOR: "descriptor",
    TENKEI_ENV_MISSING: undefined,
    TENKEI_ORACLE_BUT_USER_OWNED: "tracked",
    TENKEI_ORACLE_ACTIVE_MUTATION: "runner-controlled",
    TENKEI_ENV_REMOVE: "deleted",
    TENKEI_ENV_DEFINE_FAILED: "before",
    TENKEI_ENV_EMPTY: "",
  });
  const observations = entries.filter(({ kind, pid: producer }) => kind === "env" && producer === pid);
  const find = (name: string) => observations.filter((entry) => entry.name === name).map(({ digest }) => digest);
  assert.deepEqual(find("TENKEI_ENV_LOOKUP"), [sha("=" + privateValue)]);
  assert.deepEqual(find("TENKEI_ENV_HAS"), [sha("=")]);
  assert.deepEqual(find("TENKEI_ENV_DESCRIPTOR"), [sha("=descriptor")]);
  assert.deepEqual(find("TENKEI_ENV_MISSING"), ["missing"]);
  assert.deepEqual(find("TENKEI_ORACLE_BUT_USER_OWNED"), [sha("=tracked")]);
  assert.deepEqual(find("TENKEI_ENV_DEFINE_FAILED"), [sha("=before")]);
  for (const name of ["TENKEI_ENV_DEFINED", "TENKEI_ENV_LOCAL", "TENKEI_ENV_REMOVE", "TENKEI_ORACLE_ACTIVE_MUTATION"]) {
    assert.deepEqual(find(name), []);
  }
  const listing = entries.find(({ kind, ignored }) => kind === "env_keys" && ignored?.includes("TENKEI_ENV_LOCAL"));
  assert.ok(listing?.ignored);
  assert.ok(listing.ignored.includes("TENKEI_ENV_LOOKUP"));
  assert.ok(listing.ignored.includes("TENKEI_ENV_DEFINED"));
  assert.ok(listing.ignored.includes("TENKEI_ENV_REMOVE"));
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), false);
  assert.equal(readFileSync(journal, "utf8").includes(privateValue), false);
});

test("overridden and shared Worker environments record their observed values", (t) => {
  const { entries, pid } = fixture(t).run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { SHARE_ENV, Worker } from "node:worker_threads";
    const child = new Worker('require("node:assert/strict").equal(process.env.TENKEI_ENV_WORKER, "explicit");', {
      eval: true, env: { TENKEI_ENV_WORKER: "explicit" },
    });
    assert.deepEqual(await once(child, "exit"), [0]);

    process.env.TENKEI_ENV_SHARED = "local";
    const shared = new Worker('process.env.TENKEI_ENV_SHARED = "changed";', { eval: true, env: SHARE_ENV });
    assert.deepEqual(await once(shared, "exit"), [0]);
    assert.equal(process.env.TENKEI_ENV_SHARED, "changed");
  `);
  const override = entries.find(({ kind, name }) => kind === "env" && name === "TENKEI_ENV_WORKER");
  assert.equal(override?.digest, sha("=explicit"));
  assert.equal(override.pid, pid);
  assert.ok(override.thread > 0);
  assert.equal(override.exact, process.platform === "win32" ? true : undefined);
  const shared = entries.find(({ kind, name, thread }) => kind === "env" &&
    name === "TENKEI_ENV_SHARED" && thread === 0);
  assert.equal(shared?.digest, sha("=changed"));
});

test("replacing process.env makes observation incomplete", (t) => {
  const { entries } = fixture(t).run(`
    import assert from "node:assert/strict";
    process.env = { TENKEI_ENV_REPLACED: "new" };
    assert.equal(process.env.TENKEI_ENV_REPLACED, "new");
  `);
  assert.equal(entries.at(-2)?.kind, "incomplete");
});

test("module resolution captures the logical symlink and manifests before canonical load", {
  skip: process.platform === "win32",
}, (t) => {
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "node_modules", "input-probe"), { recursive: true });
  put("target.mjs", "export const target = true;");
  symlinkSync("target.mjs", join(directory, "logical.mjs"));
  const manifest = JSON.stringify({ exports: "./marker.mjs" });
  put("node_modules/input-probe/package.json", manifest);
  put("node_modules/input-probe/marker.mjs", "export const marker = true;");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { target } from "./logical.mjs";
    import { marker } from "input-probe";
    assert.ok(target && marker);
  `);
  assert.equal(entries.some(({ kind }) => kind === "incomplete"), false);
  assert.ok(entries.some(({ source, path, digest }) =>
    source === "lstat" && path === join(directory, "logical.mjs") && digest === sha("link\0target.mjs")));
  assert.ok(entries.some(({ source, path, digest }) =>
    source === undefined && path === join(directory, "node_modules/input-probe/package.json") && digest === sha(manifest)));
});

test("path streams retain native behavior and record whole inputs and ordered successful writes", (t) => {
  const { directory, put, run } = fixture(t);
  put("range.txt", "abcdef");
  put("append.txt", "prior");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { ReadStream, WriteStream, createReadStream, createWriteStream } from "node:fs";
    import { pipeline } from "node:stream/promises";
    const read = createReadStream(new URL("./range.txt", import.meta.url),
      { flags: "r+", start: 2, end: 4, highWaterMark: 1 });
    assert.ok(read instanceof ReadStream);
    assert.equal(read.readableFlowing, null);
    assert.equal(read.listenerCount("data"), 0);
    assert.equal(read.listenerCount("error"), 0);
    const chunks = [];
    for await (const chunk of read) chunks.push(chunk);
    assert.equal(Buffer.concat(chunks).toString(), "cde");
    await pipeline(createReadStream("range.txt"), createWriteStream("copy.txt"));
    const output = createWriteStream("append.txt", Object.create({ flags: "sa" }));
    assert.ok(output instanceof WriteStream);
    const finished = once(output, "finish");
    output.end("-added");
    await finished;
    let copy = "";
    for await (const chunk of createReadStream("copy.txt", { encoding: "utf8" })) copy += chunk;
    assert.equal(copy, "abcdef");
  `);
  assert.ok(!entries.some(({ kind }) => kind === "incomplete"));
  const captures = (name: string) => entries.filter(({ path }) => path === join(directory, name));
  assert.equal(captures("range.txt").find(({ kind }) => kind === "read")?.digest, sha("abcdef"));
  assert.ok(captures("range.txt").some(({ source }) => source === "stat"));
  assert.ok(captures("range.txt").some(({ source }) => source === "lstat"));
  assert.deepEqual(captures("copy.txt").map(({ kind }) => kind), ["write", "read"]);
  assert.deepEqual(captures("append.txt").map(({ kind, digest }) => [kind, digest]),
    [["read", sha("prior")], ["write", undefined]]);
  assert.equal(readFileSync(join(directory, "append.txt"), "utf8"), "prior-added");
});

test("an empty read-only write stream leaves the existing file an input", (t) => {
  const { directory, put, run } = fixture(t);
  put("shared.txt", "pre-existing");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { createWriteStream, readFileSync } from "node:fs";
    import { finished } from "node:stream/promises";
    const stream = createWriteStream("shared.txt", { flags: null });
    stream.end();
    await finished(stream);
    assert.equal(readFileSync("shared.txt", "utf8"), "pre-existing");
  `);
  assert.ok(!entries.some(({ kind }) => kind === "incomplete"));
  const file = entries.filter(({ path }) => path === join(directory, "shared.txt"));
  assert.ok(file.some(({ kind, digest }) => kind === "read" && digest === sha("pre-existing")));
  assert.ok(!file.some(({ kind }) => kind === "write"));
});

test("missing and early-closed read streams leave the application errors and data flow alone", (t) => {
  const { directory, put, run } = fixture(t);
  put("early.txt", "unconsumed");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { createReadStream } from "node:fs";
    const missing = createReadStream("absent/child.txt");
    await assert.rejects(once(missing, "end"), { code: "ENOENT" });
    const early = createReadStream("early.txt");
    const closed = once(early, "close");
    early.destroy();
    await closed;
    assert.equal(early.readableFlowing, null);
  `);
  assert.ok(!entries.some(({ kind }) => kind === "incomplete"));
  assert.ok(entries.some(({ path, digest }) => path === join(directory, "absent/child.txt") && digest === "missing"));
  assert.ok(entries.some(({ path, digest, source }) =>
    path === join(directory, "absent") && digest === "missing" && source === "stat"));
  assert.ok(entries.some(({ path, digest }) => path === join(directory, "early.txt") && digest === sha("unconsumed")));
});

test("a stream input that changes after opening cannot look reusable", (t) => {
  const { directory, put, run } = fixture(t);
  put("moving.txt", "before");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { createReadStream, writeFileSync } from "node:fs";
    const stream = createReadStream("moving.txt", { encoding: "utf8", highWaterMark: 2 });
    stream.once("open", () => writeFileSync("moving.txt", "afterward"));
    let text = "";
    for await (const part of stream) text += part;
    assert.equal(text, "afterward");
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
  assert.ok(entries.some(({ kind, path, digest }) =>
    kind === "read" && path === join(directory, "moving.txt") && digest === sha("afterward")));
});

test("failed writes, explicit stream descriptors and custom filesystem options are conservative", (t) => {
  const { directory, put, run } = fixture(t);
  put("existing.txt", "prior");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { closeSync, createReadStream, createWriteStream, openSync, readFileSync, read, open, close } from "node:fs";
    const write = createWriteStream("existing.txt", { flags: "wx" });
    const failure = once(write, "finish");
    write.end("rejected");
    await assert.rejects(failure, { code: "EEXIST" });
    assert.equal(readFileSync("existing.txt", "utf8"), "prior");
    const fd = openSync("existing.txt", "r");
    try {
      const descriptor = createReadStream("unused-by-node.txt", { fd, autoClose: false, encoding: "utf8" });
      let actual = "";
      for await (const part of descriptor) actual += part;
      assert.equal(actual, "prior");
    } finally { closeSync(fd); }
    const custom = createReadStream("existing.txt", { fs: { read, open, close }, encoding: "utf8" });
    let actual = "";
    for await (const part of custom) actual += part;
    assert.equal(actual, "prior");
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
  assert.ok(!entries.some(({ kind, path }) => kind === "write" && path === join(directory, "existing.txt")));
  assert.ok(!entries.some(({ path }) => path === join(directory, "unused-by-node.txt")));
});

test("exclusive append records absence without mistaking the created file for a prior input", (t) => {
  const { directory, run } = fixture(t);
  const { entries } = run(`
    import { once } from "node:events";
    import { createWriteStream, unlinkSync } from "node:fs";
    const write = createWriteStream("exclusive.txt", { flags: "ax" });
    const closed = once(write, "close");
    write.end("created");
    await closed;
    unlinkSync("exclusive.txt");
  `);
  assert.ok(!entries.some(({ kind }) => kind === "incomplete"));
  assert.deepEqual(entries.filter(({ path }) => path === join(directory, "exclusive.txt")).map(
    ({ kind, source, digest }) => [kind, source, digest],
  ), [["read", "lstat", "missing"], ["write", undefined, undefined]]);
});

test("relative streams opened after a cwd change cannot certify the original pathname", (t) => {
  const { directory, put, run } = fixture(t);
  mkdirSync(join(directory, "other"));
  put("relative.txt", "same");
  put("other/relative.txt", "same");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { createReadStream, createWriteStream, existsSync } from "node:fs";
    const read = createReadStream("relative.txt", { encoding: "utf8" });
    const write = createWriteStream("relative.output");
    const closed = once(write, "close");
    process.chdir("other");
    write.end("written under the new cwd");
    let text = "";
    for await (const part of read) text += part;
    assert.equal(text, "same");
    await closed;
    assert.ok(existsSync("relative.output"));
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
  assert.ok(!entries.some(({ kind, path }) => kind === "write" && path === join(directory, "relative.output")));
});

test("exclusive stream creation after a present snapshot is incomplete", (t) => {
  const { directory, put, run } = fixture(t);
  put("replace.txt", "same");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { createWriteStream, readFileSync, unlinkSync } from "node:fs";
    const write = createWriteStream("replace.txt", { flags: "wx" });
    const closed = once(write, "close");
    unlinkSync("replace.txt");
    write.end("same");
    await closed;
    assert.equal(readFileSync("replace.txt", "utf8"), "same");
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
  assert.ok(!entries.some(({ kind, path }) => kind === "write" && path === join(directory, "replace.txt")));
});

test("changing a stream descriptor cannot certify the original file", (t) => {
  const { put, run } = fixture(t);
  put("original.txt", "old");
  put("replacement.txt", "new");
  const { entries } = run(`
    import assert from "node:assert/strict";
    import { closeSync, createReadStream, openSync } from "node:fs";
    const read = createReadStream("original.txt", { autoClose: false, encoding: "utf8" });
    let original;
    let replacement;
    read.once("open", (fd) => {
      original = fd;
      replacement = openSync("replacement.txt", "r");
      read.fd = replacement;
    });
    let text = "";
    for await (const part of read) text += part;
    assert.equal(text, "new");
    closeSync(original);
    closeSync(replacement);
  `);
  assert.ok(entries.some(({ kind }) => kind === "incomplete"));
});
