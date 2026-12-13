import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { EventEmitter, once } from "node:events";
import fs, { readFileSync, statSync, writeFileSync } from "node:fs";
import { appendFile, readFile, readdir, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate as immediate, setInterval as interval, setTimeout as timeout } from "node:timers";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { pathToFileURL } from "node:url";
import test, { type TestContext } from "node:test";
import { IOReplayError, replayIO, type IOContext } from "./io.ts";
import { recordNodeIO, replayNodeIO } from "./node-io.ts";

function fixture(t: TestContext) {
  const dir = fs.mkdtempSync(join(tmpdir(), "tenkei-node-"));
  t.after(() => rm(dir, { force: true, recursive: true }));
  return dir;
}

test("replay a deleted directory, metadata, buffers, callbacks, and OS failures", async t => {
  const dir = fixture(t);
  const file = join(dir, "input");
  writeFileSync(file, Buffer.from([0, 255, 127]));
  const driver = async () => {
    const info = statSync(file);
    const big = await stat(file, { bigint: true });
    const entries = await readdir(dir, { withFileTypes: true });
    const data = await new Promise<Buffer>((resolve, reject) =>
      fs.readFile(file, (error, bytes) => error ? reject(error) : resolve(bytes)));
    assert.throws(() => readFileSync(join(dir, "missing")), {
      code: "ENOENT", path: join(dir, "missing"), syscall: "open",
    });
    return [fs.existsSync(file), info.size, info.mtime.getTime(), info.isFile(),
      big.size, big.isDirectory(), big.mtimeNs, data.readUInt16LE(),
      entries.map(item => [item.name, item.isFile()]), await readFile(pathToFileURL(file))];
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.equal(tape.calls.length, 7);
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
});

test("directory iteration replays nested entries, Buffer names and early exit after deletion", async t => {
  const root = fixture(t);
  fs.mkdirSync(join(root, "nested"));
  writeFileSync(join(root, "nested", "leaf"), "");
  fs.symlinkSync("nested/leaf", join(root, "alias"));
  const driver = async (bufferSize = 1) => {
    const dir = await fs.promises.opendir(pathToFileURL(root), { recursive: true, bufferSize });
    assert.ok(dir instanceof fs.Dir);
    assert.equal(dir.path, root);
    const entries = [];
    for await (const item of dir) {
      assert.ok(item instanceof fs.Dirent);
      entries.push([item.parentPath, item.name, item.isDirectory(), item.isFile(), item.isSymbolicLink()]);
    }
    assert.throws(() => dir.readSync(), { code: "ERR_DIR_CLOSED" });
    await dir[Symbol.asyncDispose]();
    const partial: fs.Dir = Reflect.apply(fs.opendirSync, fs, [root, { encoding: "buffer" }]);
    for await (const item of partial) {
      assert.ok(Buffer.isBuffer(item.name));
      entries.push(item.name);
      break;
    }
    assert.throws(() => partial.closeSync(), { code: "ERR_DIR_CLOSED" });
    return entries;
  };
  const native = await driver();
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  assert.equal(value.length, 4);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(2)), { kind: "drift" });
});

test("directory cursors distinguish two opens of one path, mixed reads, EOF and closed handles", async t => {
  const root = fixture(t);
  writeFileSync(join(root, "a"), "");
  writeFileSync(join(root, "b"), "");
  const driver = async (swap = false) => {
    const left = fs.opendirSync(root);
    const right = await promisify(fs.opendir)(root);
    const first = (swap ? right : left).readSync();
    const second = await new Promise<fs.Dirent | null>((resolve, reject) =>
      left.read((error, item) => error ? reject(error) : resolve(item)));
    const again = await right.read();
    assert.equal(await left.read(), null);
    assert.equal(left.readSync(), null);
    await new Promise<void>((resolve, reject) => left.close(error => error ? reject(error) : resolve()));
    assert.throws(() => left.read(() => {}), { code: "ERR_DIR_CLOSED" });
    await assert.rejects(left.read(), { code: "ERR_DIR_CLOSED" });
    right[Symbol.dispose]();
    right[Symbol.dispose]();
    return [first?.name, second?.name, again?.name];
  };
  const native = await driver();
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  assert.equal(value[0], value[2]);
  assert.notEqual(value[0], value[1]);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(true)), { kind: "drift" });
});

test("directory open failures survive a new filesystem and leaked handles invalidate a run", async t => {
  const root = fixture(t);
  const missing = join(root, "missing");
  const driver = async () => {
    assert.throws(() => fs.opendirSync(missing), { code: "ENOENT" });
    await assert.rejects(promisify(fs.opendir)(missing), { code: "ENOENT" });
    await assert.rejects(fs.promises.opendir(missing), { code: "ENOENT" });
  };
  const { tape } = await recordNodeIO(driver);
  fs.mkdirSync(missing);
  await replayNodeIO(tape, driver);
  await assert.rejects(recordNodeIO(() => fs.opendirSync(root)), { kind: "invalid" });
  const recorded = await recordNodeIO(async () => (await fs.promises.opendir(root)).close());
  await assert.rejects(replayNodeIO(recorded.tape, () => fs.promises.opendir(root)), { kind: "invalid" });
});

test("disposable copy destinations replay without creating or removing live directories", async t => {
  const root = fixture(t);
  const source = join(root, "input");
  writeFileSync(source, "capture");
  const driver = async (prefix = "stage-", include = true) => {
    using first = fs.mkdtempDisposableSync(join(root, prefix));
    await using second = await fs.promises.mkdtempDisposable(join(root, "async-"));
    fs.cpSync(source, join(first.path, "item"), { filter: () => include });
    await fs.promises.cp(first.path, second.path, { recursive: true, filter: async () => true });
    return [first.path, second.path, await readFile(join(second.path, "item"), "utf8")];
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.equal(value[2], "capture");
  fs.unlinkSync(source);
  assert.deepEqual(fs.readdirSync(root), []);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  assert.deepEqual(fs.readdirSync(root), []);
  for (const path of value.slice(0, 2)) {
    fs.mkdirSync(path);
    writeFileSync(join(path, "item"), "keep");
  }
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver("stage-", false)), { kind: "drift" });
  for (const path of value.slice(0, 2)) assert.equal(readFileSync(join(path, "item"), "utf8"), "keep");
  await assert.rejects(replayNodeIO(tape, () => driver("changed-")), { kind: "drift" });
});

test("failed capture still disposes temporary directories", async t => {
  const root = fixture(t);
  await assert.rejects(recordNodeIO(async () => {
    using first = fs.mkdtempDisposableSync(join(root, "first-"));
    await using second = await fs.promises.mkdtempDisposable(join(root, "second-"));
    fs.cpSync(first.path, second.path, { filter: () => Promise.resolve(true) as unknown as boolean });
  }), { kind: "invalid" });
  assert.deepEqual(fs.readdirSync(root), []);
});

test("explicit temporary removal checks which directory is removed", async t => {
  const root = fixture(t);
  const driver = async (reverse = false) => {
    const first = fs.mkdtempDisposableSync(join(root, "first-"));
    first.remove();
    const dirs = await Promise.all(["a-", "b-"].map(prefix => fs.promises.mkdtempDisposable(join(root, prefix))));
    if (reverse) dirs.reverse();
    for (const dir of dirs) await dir.remove();
  };
  const { tape } = await recordNodeIO(() => driver());
  assert.deepEqual(fs.readdirSync(root), []);
  await rm(root, { recursive: true });
  await replayNodeIO(tape, () => driver());
  await assert.rejects(replayNodeIO(tape, () => driver(true)), { kind: "drift" });
  assert.equal(fs.existsSync(root), false);
});

test("recursive copies recheck filters, nested reads and destinations without writing", async t => {
  const root = fixture(t);
  const source = join(root, "source");
  fs.mkdirSync(join(source, "skip"), { recursive: true });
  writeFileSync(join(source, "skip", "hidden"), "keep");
  writeFileSync(join(source, "a"), "keep");
  writeFileSync(join(source, "b"), "omit");
  const driver = async (change = "") => {
    const visits: string[][] = [];
    for (const api of ["sync", "callback", "promise"]) {
      const target = join(root, change === "path" ? "other" : api);
      const filter = (src: string, dest: string) => {
        visits.push([api, src, dest]);
        if (statSync(src).isDirectory()) return src !== join(source, "skip");
        return readFileSync(src, "utf8") === "keep" || change === api;
      };
      const asyncFilter = async (src: string, dest: string) => {
        await stat(change === "read" ? target : src);
        return filter(src, dest);
      };
      if (api === "sync") fs.cpSync(source, target, { recursive: true, filter });
      if (api === "callback") await new Promise<void>((resolve, reject) => {
        fs.cp(source, target, { recursive: true, filter: asyncFilter }, error => error ? reject(error) : resolve());
      });
      if (api === "promise") await fs.promises.cp(source, target, { recursive: true, filter: asyncFilter });
    }
    return visits;
  };
  const { value, tape } = await recordNodeIO(() => driver());
  for (const api of ["sync", "callback", "promise"]) {
    assert.deepEqual(fs.readdirSync(join(root, api)), ["a"]);
    assert.ok(value.some(([method, src, dest]) => method === api && src === join(source, "b") && dest === join(root, api, "b")));
  }
  assert.ok(value.every(([, src]) => src !== join(source, "skip", "hidden")));
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  for (const change of ["sync", "callback", "promise", "path", "read"]) {
    await assert.rejects(replayNodeIO(tape, () => driver(change)), { kind: "drift" });
  }
  assert.equal(fs.existsSync(root), false);
});

test("async copy visits only the root before returning to its caller", async t => {
  const root = fixture(t);
  const source = join(root, "source");
  fs.mkdirSync(source);
  writeFileSync(join(source, "item"), "data");
  const driver = async () => {
    const log: string[] = [];
    const copy = fs.promises.cp(source, join(root, "target"), {
      recursive: true,
      filter(src) {
        log.push(src);
        return true;
      },
    });
    log.push("returned");
    await copy;
    return log;
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, [source, "returned", join(source, "item")]);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

test("concurrent copies enter the root filter before returning and preserve completion order", async t => {
  const root = fixture(t);
  const file = join(root, "input");
  writeFileSync(file, "data");
  const driver = async () => {
    const log: string[] = [];
    const copy = (label: string) => fs.promises.cp(file, join(root, label), {
      async filter(src) {
        log.push(label);
        await readFile(src);
        return true;
      },
    }).then(() => log.push(label + " done"));
    const copies = [copy("a"), copy("b")];
    log.push("started");
    await Promise.all(copies);
    return log;
  };
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value.slice(0, 3), ["a", "b", "started"]);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(fs.existsSync(root), false);
});

test("copy filters check thrown and rejected errors even when caught by the driver", async t => {
  const root = fixture(t);
  const target = join(root, "unused");
  const driver = async (message: string) => {
    const errors: string[] = [];
    for (const copy of [
      () => fs.cpSync(root, target, { filter() { throw new Error(message); } }),
      () => fs.promises.cp(root, target, { async filter() { throw new Error(message); } }),
    ]) {
      try {
        await copy();
      } catch (error) {
        errors.push((error as Error).message);
      }
    }
    return errors;
  };
  const { tape, value } = await recordNodeIO(() => driver("stop"));
  assert.deepEqual(value, ["stop", "stop"]);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, () => driver("stop")), value);
  await assert.rejects(replayNodeIO(tape, () => driver("changed")), { kind: "drift" });
});

test("glob replay matches callback Dirents, patterns, exclusions and async iterator cancellation", async t => {
  const root = fixture(t);
  fs.mkdirSync(join(root, "sub"));
  for (const name of ["a.txt", "skip.txt", "sub/b.txt", "other"]) writeFileSync(join(root, name), "");
  const driver = async (pattern = "**/*.txt", endEarly = true) => {
    const sync = fs.globSync([pattern], { cwd: root, exclude: ["skip.txt"] });
    const list = await new Promise<fs.Dirent[]>((resolve, reject) =>
      fs.glob(pattern, { cwd: root, withFileTypes: true }, (error, items) => error ? reject(error) : resolve(items)));
    const matches = [];
    for await (const item of fs.promises.glob(pattern, { cwd: root, withFileTypes: true })) {
      assert.ok(item instanceof fs.Dirent);
      matches.push([item.parentPath, item.name, item.isFile()]);
    }
    const partial = [];
    for await (const name of fs.promises.glob("*", { cwd: root })) {
      partial.push(name);
      if (endEarly) break;
    }
    return { sync, list: list.map(item => [item.parentPath, item.name, item.isFile()]), matches, partial };
  };
  const native = await driver();
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  assert.equal(value.sync.length, 2);
  assert.equal(value.matches.length, 3);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver("*.js")), { kind: "drift" });
  await assert.rejects(replayNodeIO(tape, () => driver(undefined, false)), { kind: "drift" });
});

test("glob replays native candidates, nested reads and predicate decisions after deletion", async t => {
  const cwd = fixture(t);
  for (const name of ["keep", "hidden"]) {
    fs.mkdirSync(join(cwd, name));
    writeFileSync(join(cwd, name, "item.txt"), "");
  }
  const rule = join(cwd, "rule");
  writeFileSync(rule, "hidden");
  const driver = async (change = "") => {
    const seen: [string, ...unknown[]][] = [];
    function exclude(api: string, item: string | fs.Dirent) {
      const name = typeof item === "string" ? item : item.name;
      if (typeof item !== "string") {
        assert.ok(item instanceof fs.Dirent);
        seen.push([api, item.parentPath, item.isDirectory()]);
      }
      seen.push([api, name]);
      return (name === readFileSync(rule, "utf8")) !== (api === change);
    }
    const sync = fs.globSync("**/*", { cwd, exclude: item => exclude("sync", item) });
    const list = await new Promise<fs.Dirent[]>((resolve, reject) =>
      fs.glob("**/*", { cwd, withFileTypes: true, exclude: item => exclude("callback", item) },
        (error, items) => error ? reject(error) : resolve(items)));
    const partial = [];
    for await (const item of fs.promises.glob("**/*", { cwd, exclude: item => exclude("iterator", item) })) {
      partial.push(item);
      if (seen.some(([api]) => api === "iterator")) break;
    }
    return { seen, sync, list: list.map(item => item.name), partial };
  };
  const native = await driver();
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  await rm(cwd, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), native);
  for (const api of ["sync", "callback", "iterator"]) {
    await assert.rejects(replayNodeIO(tape, () => driver(api)), { kind: "drift" });
  }
});

test("overlapping glob callbacks keep their own candidates and completion order", async t => {
  const cwd = fixture(t);
  for (const name of ["one", "two"]) fs.mkdirSync(join(cwd, name));
  const driver = async () => {
    const calls: string[] = [];
    const scan = (skip: string) => new Promise<string[]>((resolve, reject) => {
      fs.glob("**/*", { cwd, exclude(item) {
        calls.push(skip + "/" + item);
        return item === skip;
      } }, (error, items) => error ? reject(error) : resolve(items));
    });
    const results = await Promise.all([scan("one"), readdir(cwd), scan("two")]);
    return { calls, results };
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.ok(value.calls.length >= 4);
  await rm(cwd, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

test("glob checks caught predicate errors and rejects non-boolean results", async t => {
  const cwd = fixture(t);
  fs.mkdirSync(join(cwd, "dir"));
  const driver = (message: string) => {
    try {
      fs.globSync("**/*", { cwd, exclude() { throw new Error(message); } });
    } catch (error) {
      return (error as Error).message;
    }
  };
  const { tape } = await recordNodeIO(() => driver("bad rule"));
  assert.equal(await replayNodeIO(tape, () => driver("bad rule")), "bad rule");
  await assert.rejects(replayNodeIO(tape, () => driver("changed")), { kind: "drift" });
  await assert.rejects(recordNodeIO(() => fs.globSync("**/*", {
    cwd, exclude: () => Promise.resolve(true) as unknown as boolean,
  })), { kind: "invalid" });
});

test("replay skips writes and child launches, including nonzero exits", async t => {
  const dir = fixture(t);
  const log = join(dir, "side-effects");
  const driver = async () => {
    writeFileSync(log, "a", { flag: "ax" });
    await appendFile(log, "b");
    const script = "require('node:fs').appendFileSync(process.argv[1], 'c');console.log('ok')";
    const reply = execFileSync(process.execPath, ["-e", script, log], { encoding: "utf8" });
    const child = spawnSync(process.execPath, ["-e", script + ";process.exit(9)", log]);
    assert.throws(() => execFileSync(process.execPath, ["-e", "process.exit(4)"]), { status: 4 });
    return [reply, child.status, child.stdout.toString(), child.pid];
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.equal(readFileSync(log, "utf8"), "abcc");
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(readFileSync(log, "utf8"), "abcc");
});

test("mixed sync and async effects share order and explicit calls remain atomic", async t => {
  const dir = fixture(t);
  const file = join(dir, "input");
  writeFileSync(file, "ready");
  const driver = async (io: IOContext) => {
    const pending = readFile(file, "utf8");
    const sync = readFileSync(file, "utf8");
    const explicit = await io.call("driver", file, () => readFile(file, "utf8"));
    return [sync, await pending, explicit];
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.equal(tape.calls.length, 3);
  assert.equal(tape.calls[1].finish, 0);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  await assert.rejects(replayNodeIO(tape, () => readFileSync(file)), { kind: "drift" });
});

test("driver import reads current code and replays top-level application reads", async t => {
  const dir = fixture(t);
  const file = join(dir, "input");
  const entry = join(dir, "driver.mjs");
  const url = pathToFileURL(entry);
  const source = 'import {readFileSync} from "node:fs";export default readFileSync(' + JSON.stringify(file) + ',"utf8")';
  writeFileSync(file, "live");
  writeFileSync(entry, source);
  const { value, tape } = await recordNodeIO(async () => (await import(url.href)).default);
  assert.equal(tape.calls.length, 1);
  assert.equal(value, "live");
  await rm(file);
  writeFileSync(entry, source + ' + "-changed"');
  assert.equal(await replayNodeIO(tape, async () => (await import(url.href + "?v=2")).default), "live-changed");
});

test("synchronous descriptors replay ranges, short reads, EOF and writes with no file", async t => {
  const file = join(fixture(t), "bytes");
  const driver = (byte = 255, start = 1) => {
    const fd = fs.openSync(file, "wx+");
    try {
      fs.writeSync(fd, "abc");
      fs.writeSync(fd, Buffer.from([11, byte, 22]), 1, 1, 2);
      fs.fsyncSync(fd);
      const info = fs.fstatSync(fd);
      const bytes = Buffer.alloc(6, 7);
      const count = fs.readSync(fd, bytes, 2, 4, start);
      const eof = fs.readSync(fd, bytes, 0, 1, null);
      fs.ftruncateSync(fd, 1);
      return [info.isFile(), info.size, count, eof, bytes];
    } finally {
      fs.closeSync(fd);
    }
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [true, 3, 2, 0, Buffer.from([7, 7, 98, 255, 7, 7])]);
  assert.equal(readFileSync(file, "utf8"), "a");
  await rm(file);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(254)), { kind: "drift" });
  await assert.rejects(replayNodeIO(tape, () => driver(255, 0)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("descriptor reads preserve the cursor across errors, short buffers and reopen", async t => {
  const file = join(fixture(t), "data");
  const driver = () => {
    assert.throws(() => fs.openSync(file, "r"), { code: "ENOENT" });
    const output = fs.openSync(file, "wx");
    fs.writeSync(output, Uint8Array.of(0, 255, 1));
    fs.fdatasyncSync(output);
    fs.closeSync(output);
    const input = fs.openSync(file, "r");
    const bytes = new Uint8Array(3);
    assert.equal(fs.readSync(input, bytes.subarray(1)), 2);
    assert.equal(fs.readSync(input, bytes.subarray(0, 1)), 1);
    fs.closeSync(input);
    return bytes;
  };
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value, Uint8Array.of(1, 0, 255));
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(fs.existsSync(file), false);
});

test("callback descriptors preserve completion order, read ranges and buffer identity offline", async t => {
  const file = join(fixture(t), "input");
  writeFileSync(file, Buffer.from([0, 1, 255, 3, 4]));
  const driver = async (position = 2) => {
    const fd = await promisify(fs.open)(file, "r");
    const order: number[] = [];
    const read = (start: number) => new Promise<Buffer>((resolve, reject) => {
      const bytes = Buffer.alloc(5, 9);
      fs.read(fd, bytes, 1, 3, start, (error, count, returned) => {
        if (error) return reject(error);
        order.push(start);
        if (returned !== bytes || count !== Math.min(3, 5 - start)) return reject(new Error("wrong read result"));
        resolve(bytes);
      });
    });
    const pending = [read(4), read(0), read(position)];
    const info = fs.fstatSync(fd);
    const chunks = await Promise.all(pending);
    const target = Buffer.alloc(4, 8);
    const result = await promisify(fs.read)(fd, { buffer: target, offset: 1, length: 2, position: 1 });
    assert.equal(result.buffer, target);
    assert.equal(result.bytesRead, 2);
    await promisify(fs.close)(fd);
    return { chunks, order, target, size: info.size };
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value.chunks.map(b => [...b]), [[9, 4, 9, 9, 9], [9, 0, 1, 255, 9], [9, 255, 3, 4, 9]]);
  assert.deepEqual([...value.target], [8, 1, 255, 8]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(1)), { kind: "drift" });
});

test("vectored and scalar descriptor writes mix with synchronous reads without touching the replay host", async t => {
  const file = join(fixture(t), "output");
  const driver = async (byte = 255) => {
    const fd = fs.openSync(file, "wx+");
    try {
      const vectors = [Buffer.of(0, byte), Buffer.from("abc")];
      const written = await promisify(fs.writev)(fd, vectors);
      assert.equal(written.bytesWritten, 5);
      const buffer = Buffer.from("xyz");
      const result = await promisify(fs.write)(fd, buffer, 1, 1, 3);
      assert.equal(result.buffer, buffer);
      assert.equal(result.bytesWritten, 1);
      await promisify(fs.fsync)(fd);
      const targets = [Buffer.alloc(2, 7), Buffer.alloc(3, 7)];
      const read = await promisify(fs.readv)(fd, targets, 1);
      assert.equal(read.buffers, targets);
      assert.equal(read.bytesRead, 4);
      const copy = [Buffer.alloc(1), Buffer.alloc(4)];
      assert.equal(fs.readvSync(fd, copy, 0), 5);
      assert.equal(fs.writevSync(fd, [Buffer.of(42)], 0), 1);
      await promisify(fs.ftruncate)(fd, 2);
      const info = await promisify(fs.fstat)(fd);
      return [Buffer.concat(targets), Buffer.concat(copy), info.isFile(), info.size];
    } finally {
      fs.closeSync(fd);
    }
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [Buffer.of(255, 97, 121, 99, 7), Buffer.of(0, 255, 97, 121, 99), true, 2]);
  assert.deepEqual(readFileSync(file), Buffer.of(42, 255));
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(254)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("callback errors retain their original buffer and failed opens allocate no descriptor", async t => {
  const file = join(fixture(t), "readonly");
  const driver = async () => {
    await assert.rejects(promisify(fs.open)(file + ".missing", "r"), { code: "ENOENT" });
    const fd = await promisify(fs.open)(file, "r");
    const input = Buffer.of(23);
    const failure = await new Promise(resolve => fs.write(fd, input, (error, count, returned) =>
      resolve([error?.code, count, returned === input])));
    const { buffer, bytesRead } = await promisify(fs.read)(fd, { length: 3 });
    await promisify(fs.close)(fd);
    return [failure, bytesRead, buffer.subarray(0, bytesRead)];
  };
  writeFileSync(file, "abc");
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value, [["EBADF", 0, true], 3, Buffer.from("abc")]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

test("leaked descriptors are closed after recording and never closed on the replay host", async t => {
  const file = join(fixture(t), "bytes");
  let fd = -1;
  await assert.rejects(recordNodeIO(() => { fd = fs.openSync(file, "w"); }), { kind: "invalid" });
  assert.throws(() => fs.fstatSync(fd), { code: "EBADF" });
  const { tape } = await recordNodeIO(() => fs.closeSync(fs.openSync(file, "r")));
  const host = fs.openSync(file, "r");
  try {
    tape.calls[0].data = JSON.stringify(host);
    await assert.rejects(replayNodeIO(tape, () => fs.openSync(file, "r")), { kind: "invalid" });
    assert.ok(fs.fstatSync(host).isFile());
  } finally {
    fs.closeSync(host);
  }
});

test("foreign descriptors fail closed even if caught and builtins are restored", async t => {
  const file = join(fixture(t), "never");
  const original = fs.closeSync;
  await assert.rejects(recordNodeIO(() => {
    assert.throws(() => fs.closeSync(123456), IOReplayError);
  }), { kind: "invalid" });
  assert.equal(fs.closeSync, original);
  assert.equal(fs.existsSync(file), false);
  const { tape } = await recordNodeIO(() => writeFileSync(file, "once"));
  await assert.rejects(replayNodeIO(tape, () => {
    assert.throws(() => writeFileSync(file, "twice"), { kind: "drift" });
  }), { kind: "drift" });
  assert.equal(readFileSync(file, "utf8"), "once");
});

test("streams replay chunk boundaries, ranges, vectored writes and flush without files", async t => {
  const dir = fixture(t);
  const source = join(dir, "source");
  const destination = join(dir, "output");
  writeFileSync(source, Buffer.from([255, 65, 0, 66, 255, 67, 0]));
  const driver = async () => {
    const chunks: Buffer[] = [];
    for await (const bytes of fs.createReadStream(source, { highWaterMark: 2, start: 1, end: 5 })) {
      chunks.push(bytes);
    }
    await new Promise<void>((resolve, reject) => {
      const stream = fs.createWriteStream(destination, { flags: "wx", flush: true });
      stream.on("error", reject).on("close", resolve);
      for (const bytes of chunks) stream.write(bytes);
      stream.end();
    });
    return chunks.map(bytes => [...bytes]);
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, [[65, 0], [66, 255], [67]]);
  assert.deepEqual([...readFileSync(destination)], value.flat());
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
  assert.equal(fs.existsSync(dir), false);
});

test("readLines replays split UTF-8, CRLF and an unterminated line after deletion", async t => {
  const root = fixture(t);
  const path = join(root, "lines");
  writeFileSync(path, "x倉庫\r\n\r\n次\nend");
  const driver = async (start = 1) => {
    const file = await fs.promises.open(path);
    const lines = [];
    for await (const line of file.readLines({ start, highWaterMark: 1 })) lines.push(line);
    return lines;
  };
  const native = await driver();
  assert.deepEqual(native, ["倉庫", "", "次", "end"]);
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(0)), { kind: "drift" });
});

test("readLines supports early exit and explicit closure with a shared handle", async t => {
  const root = fixture(t);
  const path = join(root, "input");
  writeFileSync(path, "one\ntwo\nthree");
  const driver = async () => {
    await using file = await fs.promises.open(path);
    for await (const line of file.readLines({ autoClose: false, highWaterMark: 2 })) {
      assert.equal(line, "one");
      break;
    }
    const { buffer, bytesRead } = await file.read({ position: 4, length: 3 });
    return buffer.toString("utf8", 0, bytesRead);
  };
  assert.equal(await driver(), "two");
  const { tape, value } = await recordNodeIO(driver);
  assert.equal(value, "two");
  await rm(root, { recursive: true });
  assert.equal(await replayNodeIO(tape, driver), "two");
});

test("file Web streams preserve native chunk boundaries and automatic close at EOF", async t => {
  const root = fixture(t);
  const path = join(root, "data");
  writeFileSync(path, Buffer.alloc(35000, 255));
  const driver = async () => {
    const file = await fs.promises.open(path);
    const stream = file.readableWebStream({ autoClose: true });
    assert.throws(() => file.readableWebStream(), { code: "ERR_INVALID_STATE" });
    const chunks = [];
    for await (const bytes of stream) chunks.push([bytes.length, bytes[0], bytes.at(-1)]);
    assert.equal(file.fd, -1);
    return chunks;
  };
  const native = await driver();
  const { tape, value } = await recordNodeIO(driver);
  assert.deepEqual(value, native);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), native);
  assert.equal(fs.existsSync(root), false);
});

test("file byte readers fill offset views, preserve the shared cursor and check read size", async t => {
  const root = fixture(t);
  const path = join(root, "bytes");
  writeFileSync(path, Buffer.of(0, 1, 255, 3, 4, 5));
  const driver = async (size = 3) => {
    await using file = await fs.promises.open(path);
    await file.read({ length: 1 });
    const reader = file.readableWebStream().getReader({ mode: "byob" });
    const chunks = [];
    for (;;) {
      const input = new Uint8Array(size + 2).fill(42);
      const { done, value } = await reader.read(input.subarray(1, size + 1));
      assert.equal(input.byteLength, 0);
      assert.ok(value);
      chunks.push([done, value.byteOffset, ...new Uint8Array(value.buffer)]);
      if (done) break;
    }
    assert.notEqual(file.fd, -1);
    return chunks;
  };
  const native = await driver();
  assert.deepEqual(native, [[false, 1, 42, 1, 255, 3, 42], [false, 1, 42, 4, 5, 42, 42], [true, 1, 42, 42, 42, 42, 42]]);
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(2)), { kind: "drift" });
});

test("file byte readers accept requests larger than the default allocation", async t => {
  const root = fixture(t);
  const path = join(root, "large");
  writeFileSync(path, Buffer.alloc(50000, 123));
  const driver = async () => {
    await using file = await fs.promises.open(path);
    const reader = file.readableWebStream().getReader({ mode: "byob" });
    const { value } = await reader.read(new Uint8Array(65536));
    return [value?.length, value?.at(-1)];
  };
  const expected = await driver();
  assert.deepEqual(expected, [50000, 123]);
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, expected);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, driver), expected);
});

test("file Web stream read errors remain catchable after the source disappears", async t => {
  const root = fixture(t);
  const driver = async () => {
    await using file = await fs.promises.open(root);
    const reader = file.readableWebStream().getReader();
    await assert.rejects(reader.read(), { code: "EISDIR" });
  };
  const { tape } = await recordNodeIO(driver);
  await rm(root, { recursive: true });
  await replayNodeIO(tape, driver);
});

test("file Web stream cancellation checks the reason and permits further reads by default", async t => {
  const root = fixture(t);
  const path = join(root, "data");
  writeFileSync(path, "abcdef");
  const driver = async (reason = "stop", autoClose = false) => {
    await using file = await fs.promises.open(path);
    const reader = file.readableWebStream({ autoClose }).getReader({ mode: "byob" });
    await reader.read(new Uint8Array(2));
    await reader.cancel(reason);
    return file.fd < 0 ? "closed" : file.readFile("utf8");
  };
  for (const auto of [false, true]) {
    const native = await driver("stop", auto);
    assert.equal(native, auto ? "closed" : "cdef");
    const { tape, value } = await recordNodeIO(() => driver("stop", auto));
    assert.equal(value, native);
    fs.unlinkSync(path);
    assert.equal(await replayNodeIO(tape, () => driver("stop", auto)), native);
    await assert.rejects(replayNodeIO(tape, () => driver("changed", auto)), { kind: "drift" });
    await assert.rejects(replayNodeIO(tape, () => driver("stop", !auto)), { kind: "drift" });
    writeFileSync(path, "abcdef");
  }
});

test("closing a handle cancels a pending BYOB read and leaves later reads at EOF", async t => {
  const root = fixture(t);
  const path = join(root, "data");
  writeFileSync(path, "abcdef");
  const driver = async () => {
    const file = await fs.promises.open(path);
    const stream = file.readableWebStream();
    stream.getReader({ mode: "byob" }).releaseLock();
    const reader = stream.getReader({ mode: "byob" });
    const pending = reader.read(new Uint8Array(2));
    await file.close();
    const first = await pending;
    const next = await reader.read(new Uint8Array(2));
    return [first.done, first.value, next.done, next.value?.length];
  };
  const native = await driver();
  assert.deepEqual(native, [true, undefined, true, 0]);
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, native);
  await rm(root, { recursive: true });
  assert.deepEqual(await replayNodeIO(tape, driver), native);
});

test("explicit handle closure ends a file Web stream without another read", async t => {
  const root = fixture(t);
  const path = join(root, "data");
  writeFileSync(path, "abcdef");
  const driver = async () => {
    const file = await fs.promises.open(path);
    const reader = file.readableWebStream().getReader();
    await file.close();
    return (await reader.read()).done;
  };
  assert.equal(await driver(), true);
  const { tape, value } = await recordNodeIO(driver);
  assert.equal(value, true);
  await rm(root, { recursive: true });
  assert.equal(await replayNodeIO(tape, driver), true);
});

test("FileHandle streams replay partial reads and flushed writes after the directory is removed", async t => {
  const dir = fixture(t);
  const source = join(dir, "source");
  const destination = join(dir, "destination");
  writeFileSync(source, Buffer.of(0, 255, 1, 2, 3, 4));
  const driver = async (byte = 7, start = 1) => {
    const input = await fs.promises.open(source, "r");
    const chunks: Buffer[] = [];
    for await (const chunk of input.createReadStream({ start, end: 5, highWaterMark: 2 })) chunks.push(chunk);
    assert.equal(input.fd, -1);
    const output = await fs.promises.open(destination, "wx");
    assert.ok(output instanceof EventEmitter);
    let closes = 0;
    output.on("close", () => closes++);
    const stream = output.createWriteStream({ flush: true });
    const closed = once(stream, "close");
    stream.cork();
    for (const chunk of chunks) stream.write(chunk);
    stream.end(Buffer.of(byte));
    await closed;
    assert.equal(output.fd, -1);
    assert.equal(closes, 1);
    return chunks.map(chunk => [...chunk]);
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [[255, 1], [2, 3], [4]]);
  assert.deepEqual([...readFileSync(destination)], [...value.flat(), 7]);
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(8)), { kind: "drift" });
  await assert.rejects(replayNodeIO(tape, () => driver(7, 0)), { kind: "drift" });
  assert.equal(fs.existsSync(dir), false);
});

test("FileHandle close listeners see the same descriptor and order in native, record and replay", async t => {
  const file = join(fixture(t), "data");
  writeFileSync(file, "abcdef");
  const driver = async () => {
    const handle = await fs.promises.open(file);
    const events: string[] = [];
    assert.ok(handle instanceof EventEmitter);
    const removed = () => events.push("removed");
    handle.on("close", removed).off("close", removed);
    const closed = once(handle, "close");
    handle.on("close", function (this: typeof handle) {
      assert.equal(this, handle);
      events.push("close " + this.fd);
    });
    const pending = handle.close();
    events.push("called");
    await pending;
    await closed;
    await handle.close();
    return events;
  };
  const native = await driver();
  assert.deepEqual(native, ["close -1", "called"]);
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, native);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), native);
});

test("closing a FileHandle releases shared streams with autoClose disabled", async t => {
  const file = join(fixture(t), "data");
  writeFileSync(file, "abcdef");
  const driver = async () => {
    const handle = await fs.promises.open(file);
    const first = fs.createReadStream(file, { fd: handle, autoClose: false, end: 1 });
    const second = handle.createReadStream({ autoClose: false, start: 2, end: 4 });
    const closed = Promise.all([once(first, "close"), once(second, "close")]);
    const parts = [];
    for await (const chunk of first) parts.push(chunk.toString());
    for await (const chunk of second) parts.push(chunk.toString());
    assert.equal(first.closed, false);
    assert.equal((await handle.stat()).size, 6);
    await handle.close();
    await closed;
    assert.equal(handle.fd, -1);
    return parts;
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, ["ab", "cde"]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
});

test("streams use only descriptors opened in the current driver", async t => {
  const file = join(fixture(t), "numbers");
  const driver = async () => {
    const fd = fs.openSync(file, "wx+");
    const output = fs.createWriteStream(file, { fd, autoClose: false });
    const finished = once(output, "finish");
    output.end("stock");
    await finished;
    const input = fs.createReadStream(file, { fd, start: 1, end: 3 });
    let result = "";
    for await (const chunk of input) result += chunk;
    return result;
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.equal(value, "toc");
  await rm(file);
  assert.equal(await replayNodeIO(tape, driver), value);
  assert.equal(fs.existsSync(file), false);
  const host = fs.openSync(file, "w");
  try {
    await assert.rejects(recordNodeIO(() => fs.createWriteStream(file, { fd: host })), { kind: "invalid" });
    assert.equal(fs.fstatSync(host).size, 0);
  } finally {
    fs.closeSync(host);
  }
});

test("FileHandle replays positional reads into the caller's buffer and skips writes", async t => {
  const file = join(fixture(t), "data");
  writeFileSync(file, "hello");
  const driver = async () => {
    const handle = await fs.promises.open(file, "r+");
    try {
      const dst = Buffer.alloc(5, 45);
      const result = await handle.read(dst, 1, 3, 1);
      assert.equal(result.buffer, dst);
      const written = await handle.write(Buffer.from("!"), 0, 1, 5);
      await handle.sync();
      const info = await handle.stat();
      return [dst.toString(), result.bytesRead, written.bytesWritten, info.size, info.isFile()];
    } finally {
      await handle.close();
    }
  };
  const { value, tape } = await recordNodeIO(driver);
  assert.deepEqual(value, ["-ell-", 3, 1, 6, true]);
  assert.equal(readFileSync(file, "utf8"), "hello!");
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, driver), value);
  assert.equal(fs.existsSync(file), false);
});

test("file metadata and typed whole-file writes replay without recreating the file", async t => {
  const file = join(fixture(t), "metadata");
  const driver = async (time = 1234567890) => {
    const raw = Uint8Array.of(0, 1, 2, 3, 4, 5);
    writeFileSync(file, new Uint16Array(raw.buffer, 2, 2));
    await promisify(fs.writeFile)(file, new DataView(raw.buffer, 1, 2), { flag: "a" });
    const fd = fs.openSync(file, "r+");
    try {
      fs.fchmodSync(fd, 0o600);
      await promisify(fs.futimes)(fd, time, time);
      const info = fs.fstatSync(fd);
      return [info.mtimeMs, ...readFileSync(file)];
    } finally {
      fs.closeSync(fd);
    }
  };
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [1234567890000, 2, 3, 4, 5, 1, 2]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(1234567891)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("binary views preserve byte offsets and partial reads across descriptor APIs", async t => {
  const file = join(fixture(t), "views");
  const driver = async (byte = 5) => {
    const fd = fs.openSync(file, "w+");
    try {
      const raw = Uint8Array.of(90, 1, 2, 3, 4, byte, 6, 91);
      const view = new DataView(raw.buffer, 1, 6);
      const written = await promisify(fs.write)(fd, view, 1, 4, 0);
      assert.equal(written.buffer, view);
      const target = new Uint8Array(10).fill(99);
      const words = new Uint16Array(target.buffer, 2, 3);
      assert.equal(fs.readSync(fd, words, 1, 3, 0), 3);
      const vectors = [new DataView(target.buffer, 1, 2), new Int16Array(target.buffer, 6, 2)];
      const read = await promisify(fs.readv)(fd, vectors, 1);
      assert.equal(read.buffers, vectors);
      return [read.bytesRead, ...target];
    } finally {
      fs.closeSync(fd);
    }
  };
  const native = await driver();
  const { value, tape } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  assert.deepEqual(value, [3, 99, 3, 4, 2, 3, 4, 5, 99, 99, 99]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(6)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("whole-file operations and typed views share a FileHandle cursor on replay", async t => {
  const file = join(fixture(t), "bulk");
  const driver = async (byte = 4) => {
    const raw = Uint8Array.of(44, 45, 1, 2, 3, byte, 5, 46);
    const words = new Uint16Array(raw.buffer, 2, 2);
    const tail = new DataView(raw.buffer, 6, 1);
    const output = await fs.promises.open(file, "w");
    try {
      await fs.promises.writeFile(output, words);
      await fs.promises.appendFile(output, tail);
      const written = await output.writev([tail, words]);
      assert.equal(written.buffers[0], tail);
      assert.equal((await output.write(words, 1, 2)).buffer, words);
    } finally {
      await output.close();
    }
    const input = await fs.promises.open(file, "r");
    try {
      const dst = new Uint8Array(10).fill(99);
      const first = new DataView(dst.buffer, 1, 4);
      assert.equal((await input.read({ buffer: first, offset: 1, length: 2 })).buffer, first);
      const vectors = [new Uint16Array(dst.buffer, 4, 2), new DataView(dst.buffer, 8, 1)];
      assert.equal((await input.readv(vectors)).buffers, vectors);
      return [[...dst], [...await fs.promises.readFile(input)]];
    } finally {
      await input.close();
    }
  };
  const native = await driver();
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, native);
  assert.deepEqual(value, [[99, 99, 1, 2, 3, 4, 5, 5, 1, 99], [2, 3, 4, 2, 3]]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), native);
  await assert.rejects(replayNodeIO(tape, () => driver(8)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("FileHandle options and vectored transfers replay only the bytes read", async t => {
  const file = join(fixture(t), "vectors");
  const driver = async (byte = 255) => {
    const handle = await fs.promises.open(file, "wx+");
    try {
      const outgoing = [Buffer.of(1, 2), Uint8Array.of(byte, 4)];
      const written = await handle.writev(outgoing, 0);
      assert.equal(written.buffers, outgoing);
      const incoming = [Uint8Array.of(8), Buffer.alloc(4, 7)];
      const read = await handle.readv(incoming, 1);
      assert.equal(read.buffers, incoming);
      const target = Buffer.alloc(4, 6);
      const part = await handle.read({ buffer: target, position: 2, offset: 1, length: 2 });
      assert.equal(part.buffer, target);
      const allocated = await handle.read({ length: 1, position: 0 });
      return [written.bytesWritten, read.bytesRead, Buffer.concat(incoming), target, allocated.buffer[0]];
    } finally {
      await handle.close();
    }
  };
  const { tape, value } = await recordNodeIO(() => driver());
  assert.deepEqual(value, [4, 3, Buffer.of(2, 255, 4, 7, 7), Buffer.of(6, 255, 4, 6), 1]);
  await rm(file);
  assert.deepEqual(await replayNodeIO(tape, () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver(254)), { kind: "drift" });
  assert.equal(fs.existsSync(file), false);
});

test("a portable replay cannot run a Node recording with missing interceptors", async t => {
  const file = join(fixture(t), "once");
  const { tape } = await recordNodeIO(() => writeFileSync(file, "once"));
  await assert.rejects(replayIO(tape, () => writeFileSync(file, "twice")), { kind: "invalid" });
  await assert.rejects(replayNodeIO({ ...tape, version: 1 }, () => writeFileSync(file, "twice")), { kind: "invalid" });
  assert.equal(readFileSync(file, "utf8"), "once");
});

test("CommonJS resolution is live while application realpath calls are recorded", async t => {
  const dir = fixture(t);
  const file = join(dir, "data");
  writeFileSync(file, "input");
  const driver = 'module.exports = require("node:fs").realpathSync(' + JSON.stringify(file) + ')';
  const first = join(dir, "first.cjs");
  const second = join(dir, "second.cjs");
  writeFileSync(first, driver);
  writeFileSync(second, driver + ' + "-updated"');
  const { value, tape } = await recordNodeIO(async () => (await import(pathToFileURL(first).href)).default);
  assert.equal(tape.calls.length, 1);
  await rm(file);
  assert.equal(await replayNodeIO(tape, async () => (await import(pathToFileURL(second).href)).default), value + "-updated");
});

async function recordWithUpdates<T>(file: string, driver: () => Promise<T>) {
  const timer = setInterval(() => fs.appendFileSync(file, "."), 30);
  try {
    return await recordNodeIO(driver);
  } finally {
    clearInterval(timer);
  }
}

test("watch records Buffer names, close and reads inside change listeners", { timeout: 10000 }, async t => {
  const dir = fixture(t);
  const file = join(dir, "input");
  writeFileSync(file, "before");
  const driver = async (path = dir) => {
    const results: unknown[] = [];
    const watcher = fs.watch(path, { encoding: "buffer" }, function(kind, name) {
      assert.ok(Buffer.isBuffer(name));
      results.push([kind, name, readFileSync(file, "utf8")]);
      watcher.close();
    });
    assert.equal(watcher.unref().ref(), watcher);
    const closed = once(watcher, "close");
    writeFileSync(file, "after");
    await closed;
    return results;
  };
  const { tape, value } = await recordWithUpdates(join(dir, "pulse"), () => driver());
  assert.equal(value.length, 1);
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  assert.equal(fs.existsSync(dir), false);
  await assert.rejects(replayNodeIO(tape, () => driver(file)), { kind: "drift" });
});

test("watch replays open errors and cancellation, including changed abort reasons", async t => {
  const dir = fixture(t);
  const driver = async (reason: string) => {
    assert.throws(() => fs.watch(join(dir, "missing")), { code: "ENOENT" });
    const controller = new AbortController();
    const watcher = fs.watch(dir, { signal: controller.signal });
    const closed = once(watcher, "close");
    controller.abort(reason);
    await closed;
  };
  const { tape } = await recordNodeIO(() => driver("done"));
  await rm(dir, { recursive: true });
  await replayNodeIO(tape, () => driver("done"));
  await assert.rejects(replayNodeIO(tape, () => driver("changed")), { kind: "drift" });
});

test("promises.watch replays iterator events, early return and aborted reads", { timeout: 10000 }, async t => {
  const dir = fixture(t);
  const file = join(dir, "value");
  writeFileSync(file, "initial");
  const driver = async (encoding: "ascii" | "utf8" = "utf8") => {
    const iterator = fs.promises.watch(dir, { encoding });
    const change = iterator.next();
    writeFileSync(file, "updated");
    const result = await change;
    await iterator.return?.();
    const controller = new AbortController();
    const pending = fs.promises.watch(dir, { signal: controller.signal }).next();
    controller.abort("finished");
    await assert.rejects(pending, { name: "AbortError", code: "ABORT_ERR", cause: "finished" });
    return result;
  };
  const { value, tape } = await recordWithUpdates(join(dir, "pulse"), () => driver());
  assert.equal(typeof value.value?.filename, "string");
  assert.equal(Object.getPrototypeOf(value.value!), null);
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), () => driver()), value);
  await assert.rejects(replayNodeIO(tape, () => driver("ascii")), { kind: "drift" });
});

test("watchFile shares polling listeners and replays previous and current file stats", { timeout: 10000 }, async t => {
  const dir = fixture(t);
  const file = join(dir, "status");
  writeFileSync(file, "before");
  const driver = async () => {
    const changes: unknown[] = [];
    const unused = () => assert.fail("removed listener");
    const watcher = fs.watchFile(file, { interval: 20 }, unused);
    assert.equal(watcher, fs.watchFile(pathToFileURL(file), (now, before) => {
      changes.push([now.isFile(), now.size, before.size, now.mtime.getTime()]);
      fs.unwatchFile(file);
    }));
    fs.unwatchFile(file, unused);
    await once(watcher, "stop");
    return changes;
  };
  const { tape, value } = await recordWithUpdates(file, driver);
  assert.equal(value.length, 1);
  await rm(dir, { recursive: true });
  assert.deepEqual(await replayNodeIO(JSON.parse(JSON.stringify(tape)), driver), value);
});

test("watch iterators must close and watchFile checks listener removal order", { timeout: 10000 }, async t => {
  const dir = fixture(t);
  const file = join(dir, "file");
  writeFileSync(file, "start");
  await assert.rejects(recordWithUpdates(join(dir, "pulse"), async () => {
    const notification = fs.promises.watch(dir).next();
    writeFileSync(file, "changed");
    await notification;
  }), { kind: "invalid" });
  const driver = async (reverse = false) => {
    const first = () => {};
    const second = () => {};
    const watcher = fs.watchFile(file, first);
    fs.watchFile(file, second);
    const stopped = once(watcher, "stop");
    fs.unwatchFile(file, reverse ? second : first);
    fs.unwatchFile(file);
    await stopped;
  };
  const { tape } = await recordNodeIO(() => driver());
  await replayNodeIO(tape, () => driver());
  await assert.rejects(replayNodeIO(tape, () => driver(true)), { kind: "drift" });
});

test("bounded settlement keeps Node interception through a read that schedules a write", async t => {
  const root = fixture(t);
  const input = join(root, "amount");
  const output = join(root, "audit");
  writeFileSync(input, "2");
  const options = { settleTimeoutMs: 2000 };
  const outcomes: string[] = [];
  function driver() {
    void readFile(input, "utf8")
      .then(n => appendFile(output, n))
      .then(() => outcomes.push("saved"), error => outcomes.push(error.code));
  }
  const { tape } = await recordNodeIO(driver, options);
  assert.deepEqual(outcomes, ["saved"]);
  assert.equal(readFileSync(output, "utf8"), "2");
  assert.equal(tape.calls.length, 2);
  await rm(input);
  await rm(output);
  await replayNodeIO(tape, driver, options);
  assert.deepEqual(outcomes, ["saved", "saved"]);
  assert.equal(fs.existsSync(output), false);
});

test("an awaited read can still queue a write through a chain of promise callbacks", async t => {
  const root = fixture(t);
  const input = join(root, "amount");
  const output = join(root, "audit");
  writeFileSync(input, "3");
  const options = { settleTimeoutMs: 2000 };
  let write!: Promise<void>;
  async function driver() {
    const read = readFile(input, "utf8");
    let later = read;
    for (let i = 0; i < 12; i++) later = later.then(value => value);
    write = later.then(value => appendFile(output, value));
    await read;
  }
  const { tape } = await recordNodeIO(driver, options);
  await write;
  assert.equal(tape.calls.length, 2);
  await rm(input);
  await rm(output);
  await replayNodeIO(tape, driver, options);
  await write;
  assert.equal(fs.existsSync(output), false);
});

test("a replay error keeps the fallback write inside the failed session", async t => {
  const root = fixture(t);
  const input = join(root, "amount");
  const output = join(root, "fallback");
  writeFileSync(input, "1");
  const options = { settleTimeoutMs: 2000 };
  const { tape } = await recordNodeIO(() => readFile(input), options);
  let write!: Promise<void>;
  const replay = replayNodeIO(tape, async () => {
    const read = readFile(join(root, "changed"));
    let later = read.catch(() => Buffer.from("fallback"));
    for (let i = 0; i < 15; i++) later = later.then(value => value);
    write = later.then(value => appendFile(output, value));
    void write.catch(() => {});
    await read;
  }, options);
  await assert.rejects(replay, { kind: "drift" });
  await assert.rejects(write, { kind: "drift" });
  assert.equal(fs.existsSync(output), false);
});

test("driver timers keep nested reads and writes inside the recording even after return", async t => {
  const root = fixture(t);
  const input = join(root, "stock");
  const output = join(root, "audit");
  writeFileSync(input, "2");
  const options = { settleTimeoutMs: 1000 };
  const events: string[] = [];
  const driver = (path = input) => {
    setTimeout(() => {
      void readFile(path, "utf8").then(value => {
        setImmediate(() => {
          void delay(10, value, { ref: false })
            .then(n => appendFile(output, n))
            .then(() => events.push(value), error => events.push(error.kind));
        });
      }, error => events.push(error.kind));
    }, 20).unref();
  };
  const { tape } = await recordNodeIO(() => driver(), options);
  assert.equal(tape.calls.length, 2);
  assert.deepEqual(events, ["2"]);
  assert.equal(readFileSync(output, "utf8"), "2");
  await rm(input);
  await rm(output);
  await replayNodeIO(tape, () => driver(), options);
  assert.deepEqual(events, ["2", "2"]);
  await assert.rejects(replayNodeIO(tape, () => driver(output), options), { kind: "drift" });
  await delay(60);
  assert.deepEqual(events, ["2", "2", "drift"]);
  assert.equal(fs.existsSync(output), false);
});

test("driver timers honor cancellation, refresh and self-clearing intervals without waiting for the host", async () => {
  const heartbeat = setInterval(() => {}, 1000);
  try {
    const events: string[] = [];
    const { tape } = await recordNodeIO(() => {
      clearImmediate(setImmediate(() => events.push("cancelled")));
      clearTimeout(setTimeout(() => events.push("cancelled"), 5000));
      const timer = setTimeout(() => {
        events.push("tick");
        if (events.length === 1) timer.refresh();
        else {
          const interval = setInterval(() => {
            events.push("interval");
            if (events.length === 4) clearInterval(interval);
          }, 10);
        }
      }, 10);
    }, { settleTimeoutMs: 500 });
    assert.deepEqual(tape.calls, []);
    assert.deepEqual(events, ["tick", "tick", "interval", "interval"]);
    assert.ok(heartbeat.hasRef());
  } finally {
    clearInterval(heartbeat);
  }
});

test("driver timers past the deadline cannot run after interception ends", async t => {
  const output = join(fixture(t), "escaped");
  const options = { settleTimeoutMs: 25 };
  let ticks = 0;
  const run = () => {
    setInterval(() => ticks++, 5).unref();
    setTimeout(() => writeFileSync(output, "late"), 80).unref();
  };
  await assert.rejects(recordNodeIO(run, options), { kind: "pending" });
  const atTimeout = ticks;
  await delay(120);
  assert.equal(ticks, atTimeout);
  assert.equal(fs.existsSync(output), false);
  await assert.rejects(replayNodeIO({ version: 2, calls: [] }, run, options), { kind: "pending" });
  const afterReplay = ticks;
  await delay(120);
  assert.equal(ticks, afterReplay);
  assert.equal(fs.existsSync(output), false);
});

test("a host callback can cancel a driver timer before the settlement deadline", async () => {
  let timer: NodeJS.Timeout | undefined;
  const cancel = setTimeout(() => clearTimeout(timer), 25);
  let expired = false;
  const sentinel = setTimeout(() => { expired = true; }, 1000);
  try {
    await recordNodeIO(() => {
      timer = setTimeout(() => assert.fail("cancelled timer fired"), 5000);
    }, { settleTimeoutMs: 2000 });
    assert.equal(expired, false);
  } finally {
    clearTimeout(timer);
    clearTimeout(cancel);
    clearTimeout(sentinel);
  }
});

test("timeout signals record abort listeners and onabort writes in their registration order", async t => {
  const output = join(fixture(t), "audit");
  const options = { settleTimeoutMs: 1000 };
  const events: string[] = [];
  const driver = (message = "expired") => {
    const signal = AbortSignal.timeout(35);
    const listener = {
      handleEvent(event: Event) {
        assert.equal(this, listener);
        assert.equal(event.target, signal);
        events.push(signal.reason.name);
        void appendFile(output, message).catch(() => {});
      },
    };
    signal.addEventListener("abort", listener, { once: true });
    signal.addEventListener("abort", listener);
    signal.onabort = function () {
      assert.equal(this, signal);
      events.push("onabort");
    };
  };
  const { tape } = await recordNodeIO(() => driver(), options);
  assert.equal(tape.calls.length, 1);
  assert.equal(readFileSync(output, "utf8"), "expired");
  await rm(output);
  await replayNodeIO(tape, () => driver(), options);
  assert.deepEqual(events, ["TimeoutError", "onabort", "TimeoutError", "onabort"]);
  await assert.rejects(replayNodeIO(tape, () => driver("changed"), options), { kind: "drift" });
  await delay(60);
  assert.equal(fs.existsSync(output), false);
});

test("timeout signals with detached listeners and completed fetch guards do not block settlement", async () => {
  const options = { settleTimeoutMs: 500 };
  const driver = async () => {
    const signal = AbortSignal.timeout(10000);
    const cancelled = new AbortController();
    const removed = () => assert.fail("cancelled listener");
    signal.addEventListener("abort", removed, { capture: true });
    signal.removeEventListener("abort", removed, { capture: true });
    signal.onabort = removed;
    signal.onabort = null;
    signal.addEventListener("abort", () => assert.fail("cancelled registration"), { signal: cancelled.signal });
    cancelled.abort();
    return (await fetch("data:text/plain,done", { signal })).text();
  };
  const { value, tape } = await recordNodeIO(driver, options);
  assert.equal(value, "done");
  assert.equal(await replayNodeIO(tape, driver, options), value);
});

test("timeout signals detach late callbacks when the deadline wins and leave host signals alone", async () => {
  const timeout = AbortSignal.timeout;
  const any = AbortSignal.any;
  const host = timeout(80);
  let fired = 0;
  host.addEventListener("abort", () => fired++);
  const driver = () => {
    const signal = AbortSignal.timeout(80);
    signal.onabort = () => fired++;
    signal.addEventListener("abort", () => fired++);
  };
  const options = { settleTimeoutMs: 20 };
  await assert.rejects(recordNodeIO(driver, options), { kind: "pending" });
  await assert.rejects(replayNodeIO({ version: 2, calls: [] }, driver, options), { kind: "pending" });
  await delay(130);
  assert.equal(fired, 1);
  assert.equal(AbortSignal.timeout, timeout);
  assert.equal(AbortSignal.any, any);
});

test("timeout signals composed with a host controller preserve the driver context", async t => {
  const output = join(fixture(t), "audit");
  const options = { settleTimeoutMs: 1000 };
  let calls = 0;
  function createDriver() {
    const controller = new AbortController();
    setTimeout(() => controller.abort("manual"), 35);
    return () => {
      const combined = AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]);
      combined.addEventListener("abort", () => {
        calls++;
        void appendFile(output, combined.reason).catch(() => {});
      });
    };
  }
  const { tape } = await recordNodeIO(createDriver(), options);
  assert.equal(tape.calls.length, 1);
  assert.equal(readFileSync(output, "utf8"), "manual");
  await rm(output);
  await replayNodeIO(tape, createDriver(), options);
  await delay(70);
  assert.equal(calls, 2);
  assert.equal(fs.existsSync(output), false);
});

test("timeout signals wait for an async listener even when its dependency predates replay", async t => {
  const output = join(fixture(t), "audit");
  const options = { settleTimeoutMs: 1000 };
  for (const style of ["onabort", "function", "object"]) {
    function createDriver() {
      const gate = delay(65);
      return () => {
        const signal = AbortSignal.timeout(5);
        const write = async () => {
          await gate;
          await appendFile(output, style);
        };
        if (style === "onabort") signal.onabort = write;
        else if (style === "function") signal.addEventListener("abort", write);
        else signal.addEventListener("abort", { handleEvent: write });
      };
    }
    const { tape } = await recordNodeIO(createDriver(), options);
    assert.equal(tape.calls.length, 1);
    assert.equal(readFileSync(output, "utf8"), style);
    await rm(output);
    await replayNodeIO(tape, createDriver(), options);
    await delay(85);
    assert.equal(fs.existsSync(output), false);
  }
});

test("timeout signals restore factory methods when installation fails", async () => {
  const controller = AbortController;
  const timeout = AbortSignal.timeout;
  const descriptor = Object.getOwnPropertyDescriptor(AbortSignal, "any")!;
  try {
    Object.defineProperty(AbortSignal, "any", { writable: false });
    await assert.rejects(recordNodeIO(() => {}, { settleTimeoutMs: 100 }), TypeError);
    assert.equal(AbortSignal.timeout, timeout);
    assert.equal(AbortController, controller);
  } finally {
    Object.defineProperty(AbortSignal, "any", descriptor);
    AbortSignal.timeout = timeout;
  }
});

test("timeout signals report an async callback rejection even if the driver completed", async () => {
  const failure = new RangeError("audit failed");
  const driver = () => {
    AbortSignal.timeout(10).onabort = async () => {
      await Promise.resolve();
      throw failure;
    };
  };
  const options = { settleTimeoutMs: 500 };
  await assert.rejects(recordNodeIO(driver, options), error => error === failure);
  await assert.rejects(replayNodeIO({ version: 2, calls: [] }, driver, options), error => error === failure);
});

test("manual abort handlers finish their audit after the driver returns", async t => {
  const output = join(fixture(t), "audit");
  const options = { settleTimeoutMs: 1000 };
  const original = AbortController;
  for (const combined of [false, true]) {
    function driver(payload = "rollback") {
      const gate = delay(65);
      return () => {
        class Transaction extends AbortController {}
        const controller = new Transaction();
        assert.ok(controller instanceof Transaction && controller instanceof original);
        const signal = combined ? AbortSignal.any([AbortSignal.any([controller.signal])]) : controller.signal;
        const write = async function (this: AbortSignal, event: Event) {
          assert.equal(this, signal);
          assert.equal(event.target, signal);
          await gate;
          await appendFile(output, signal.reason);
        };
        if (combined) signal.addEventListener("abort", write, { once: true });
        else signal.onabort = write;
        controller.abort(payload);
      };
    }
    const { tape } = await recordNodeIO(driver(), options);
    assert.equal(tape.calls.length, 1);
    assert.equal(readFileSync(output, "utf8"), "rollback");
    await rm(output);
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(replayNodeIO(tape, driver("changed"), options), { kind: "drift" });
    assert.equal(fs.existsSync(output), false);
    assert.equal(AbortController, original);
  }
});

test("idle manual controllers do not delay settlement or intercept host signals", async () => {
  const host = new AbortController();
  let calls = 0;
  await recordNodeIO(() => {
    const idle = new AbortController();
    idle.signal.onabort = () => assert.fail("unexpected abort");
    AbortSignal.any([idle.signal]).addEventListener("abort", () => assert.fail("unexpected abort"));
    host.signal.onabort = () => calls++;
  }, { settleTimeoutMs: 500 });
  host.abort();
  assert.equal(calls, 1);
});

test("a timed signal nested in a manual combination keeps its deadline", async () => {
  const failure = new Error("audit failed");
  await assert.rejects(recordNodeIO(() => {
    const controller = new AbortController();
    const timed = AbortSignal.any([controller.signal, AbortSignal.timeout(25)]);
    AbortSignal.any([controller.signal, timed]).onabort = async () => {
      await Promise.resolve();
      throw failure;
    };
  }, { settleTimeoutMs: 500 }), error => error === failure);
});

test("manual handlers work with an inherited signal getter on a host controller class", async () => {
  const original = AbortController;
  class HostController extends original {}
  try {
    globalThis.AbortController = HostController;
    const gate = delay(50);
    let completed = false;
    await recordNodeIO(() => {
      const controller = new AbortController();
      assert.ok(controller instanceof HostController);
      controller.signal.onabort = async () => {
        await gate;
        completed = true;
      };
      controller.abort();
    }, { settleTimeoutMs: 500 });
    assert.ok(completed);
    assert.equal(AbortController, HostController);
  } finally {
    globalThis.AbortController = original;
  }
});

test("driver timers wait for returned promises across a host gate and preserve native arguments", async t => {
  const output = join(fixture(t), "audit");
  const options = { settleTimeoutMs: 1000 };
  for (const kind of ["timeout", "immediate", "interval"]) {
    const driver = (payload = kind) => {
      const gate = delay(65);
      return () => {
        async function write(this: NodeJS.Timeout | NodeJS.Immediate, body: string, path: string) {
          assert.equal(this, handle);
          if (kind === "interval") clearInterval(this as NodeJS.Timeout);
          await gate;
          await appendFile(path, body);
        }
        const handle = kind === "immediate" ? immediate(write, payload, output)
          : kind === "interval" ? interval(write, 5, payload, output)
          : timeout(write, 5, payload, output);
      };
    };
    const { tape } = await recordNodeIO(driver(), options);
    assert.equal(tape.calls.length, 1);
    assert.equal(readFileSync(output, "utf8"), kind);
    await rm(output);
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(replayNodeIO(tape, driver("changed"), options), { kind: "drift" });
    assert.equal(fs.existsSync(output), false);
  }
});

test("timer callback errors reject the run and stop failed intervals", async () => {
  const failure = new RangeError("audit failure");
  const options = { settleTimeoutMs: 1000 };
  for (const driver of [
    () => { setTimeout(() => { throw failure; }, 5); },
    () => { setImmediate(async () => { throw failure; }); },
    () => { setInterval(async () => { throw failure; }, 5); },
  ]) {
    await assert.rejects(recordNodeIO(driver, options), error => error === failure);
    await assert.rejects(replayNodeIO({ version: 2, calls: [] }, driver, options), error => error === failure);
  }
});

test("a returned timer promise cannot outlive the settlement deadline unnoticed", async () => {
  const options = { settleTimeoutMs: 50 };
  const driver = () => { setImmediate(() => new Promise<void>(() => {})); };
  await assert.rejects(recordNodeIO(driver, options), { kind: "pending" });
  await assert.rejects(replayNodeIO({ version: 2, calls: [] }, driver, options), { kind: "pending" });
});

test("a timer can refresh its handle after awaiting a host promise", async () => {
  const options = { settleTimeoutMs: 1000 };
  let writes = 0;
  const driver = () => {
    const gate = delay(60);
    let ticks = 0;
    return (io: IOContext) => {
      const handle = setTimeout(async function (this: NodeJS.Timeout) {
        assert.equal(this, handle);
        if (++ticks === 1) {
          await gate;
          this.refresh();
        } else {
          await io.call("audit", ticks, () => ++writes);
        }
      }, 5);
    };
  };
  const { tape } = await recordNodeIO(driver(), options);
  assert.equal(tape.calls.length, 1);
  await replayNodeIO(tape, driver(), options);
  assert.equal(writes, 1);
});

test("file callbacks keep delayed writes on the tape after the driver returns", async t => {
  const root = fixture(t);
  const file = join(root, "order");
  const audit = join(root, "audit");
  const options = { settleTimeoutMs: 1500 };
  for (const kind of ["read", "missing", "exists"]) {
    if (kind !== "missing") writeFileSync(file, "reserved");
    const driver = (suffix = "") => {
      const gate = delay(80);
      async function save(value: string) {
        await gate;
        await appendFile(audit, value + suffix);
      }
      return () => {
        if (kind === "exists") fs.exists(file, exists => save(String(exists)));
        else fs.readFile(file, "utf8", (error, value) => save(error?.code ?? value));
      };
    };
    const { tape } = await recordNodeIO(driver(), options);
    assert.equal(tape.calls.length, 2);
    assert.equal(readFileSync(audit, "utf8"), kind === "read" ? "reserved" : kind === "missing" ? "ENOENT" : "true");
    await rm(audit);
    if (kind !== "missing") await rm(file);
    else writeFileSync(file, "changed");
    await replayNodeIO(tape, driver(), options);
    await assert.rejects(replayNodeIO(tape, driver("-changed"), options), { kind: "drift" });
    assert.equal(fs.existsSync(audit), false);
  }
});

test("file descriptor callbacks retain the buffer and finish nested async work before closing", async t => {
  const root = fixture(t);
  const file = join(root, "order");
  const audit = join(root, "audit");
  writeFileSync(file, "paid");
  const driver = () => {
    const gate = delay(70);
    return () => fs.open(file, "r", (openError, fd) => {
      assert.ifError(openError);
      const bytes = Buffer.alloc(4);
      fs.read(fd, bytes, 0, bytes.length, 0, async (error, count, buffer) => {
        assert.ifError(error);
        assert.equal(buffer, bytes);
        await gate;
        fs.close(fd, async closeError => {
          assert.ifError(closeError);
          await appendFile(audit, buffer.toString("utf8", 0, count));
        });
      });
    });
  };
  const options = { settleTimeoutMs: 1000 };
  const { tape } = await recordNodeIO(driver(), options);
  assert.equal(readFileSync(audit, "utf8"), "paid");
  await rm(file);
  await rm(audit);
  await replayNodeIO(tape, driver(), options);
  assert.equal(fs.existsSync(audit), false);
});

test("directory callbacks can wait for external work before closing and writing", async t => {
  const root = fixture(t);
  const file = join(root, "order");
  const audit = join(root, "audit");
  writeFileSync(file, "paid");
  const driver = () => {
    const gate = delay(70);
    return () => fs.opendir(root, (openError, dir) => {
      assert.ifError(openError);
      dir.read(async (error, entry) => {
        assert.ifError(error);
        await gate;
        dir.close(async closeError => {
          assert.ifError(closeError);
          await appendFile(audit, entry!.name);
        });
      });
    });
  };
  const options = { settleTimeoutMs: 1000 };
  const { tape } = await recordNodeIO(driver(), options);
  assert.equal(readFileSync(audit, "utf8"), "order");
  await rm(file);
  await rm(audit);
  await replayNodeIO(tape, driver(), options);
  assert.equal(fs.existsSync(audit), false);
});

test("unsettled file callbacks reach the deadline even after the read finishes", async t => {
  const file = join(fixture(t), "missing");
  await assert.rejects(recordNodeIO(() => {
    fs.readFile(file, () => new Promise<void>(() => {}));
  }, { settleTimeoutMs: 80 }), { kind: "pending" });
});

test("recording preserves native callback arity for missing metadata and writes", async t => {
  const root = fixture(t);
  const file = join(root, "order");
  const copy = join(root, "copy");
  async function driver() {
    const stat = await new Promise<unknown[]>(resolve => {
      Reflect.apply(fs.stat, fs, [file, { throwIfNoEntry: false }, (...args: unknown[]) => resolve(args)]);
    });
    const write = await new Promise<unknown[]>(resolve => {
      fs.writeFile(file, "paid", (...args) => resolve(args));
    });
    const copied = await new Promise<unknown[]>(resolve => {
      fs.cp(file, copy, (...args) => resolve(args));
    });
    return { stat, write, copied };
  }
  const native = await driver();
  await rm(file);
  await rm(copy);
  const options = { settleTimeoutMs: 1000 };
  const { value, tape } = await recordNodeIO(driver, options);
  assert.deepEqual(value, native);
  await rm(file);
  await rm(copy);
  assert.deepEqual(await replayNodeIO(tape, driver, options), native);
  assert.equal(fs.existsSync(file), false);
  assert.equal(fs.existsSync(copy), false);
});

test("a watcher close listener can finish an audit after the driver returns", async t => {
  const dir = fixture(t);
  const file = join(dir, "order");
  const audit = join(dir, "audit");
  writeFileSync(file, "paid");
  const driver = () => {
    const gate = delay(80);
    return () => {
      const watcher = fs.watch(file);
      watcher.once("close", async () => {
        await gate;
        await appendFile(audit, "closed");
      });
      watcher.close();
    };
  };
  const options = { settleTimeoutMs: 1500 };
  const { tape } = await recordNodeIO(driver(), options);
  assert.equal(readFileSync(audit, "utf8"), "closed");
  await rm(file);
  await rm(audit);
  await replayNodeIO(tape, driver(), options);
  assert.equal(fs.existsSync(audit), false);
});
