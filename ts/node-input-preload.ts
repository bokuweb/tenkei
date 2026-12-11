import { createHash } from "node:crypto";
import { errorMonitor } from "node:events";
import fs from "node:fs";
import { registerHooks, syncBuiltinESMExports } from "node:module";
import { basename, dirname, isAbsolute, join, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { types } from "node:util";
import workers from "node:worker_threads";

import { installEnvironmentCapture, type EnvironmentEntry } from "./node-input-env.ts";
import { captureResolutionInputs } from "./node-input-resolution.ts";
import { nodeInputTrackingEnabled } from "./node-input-scope.ts";

const journalVariable = "TENKEI_ORACLE_NODE_INPUTS_FILE";
const workerContext = "tenkei.node-inputs.journal";
const inherited = workers.isMainThread ? undefined : workers.getEnvironmentData(workerContext);
const journal = typeof inherited === "string" ? inherited : process.env[journalVariable];
const unknownOption = Symbol("uninspectable file option");
const listingKinds = { directory: "d", link: "l", file: "f", block: "b", character: "c", fifo: "p", socket: "s", other: "o" } as const;
if (typeof journal === "string" && isAbsolute(journal)) installInputCapture(journal);

type InputSource = "file" | "stat" | "lstat" | "dir" | "dirs";
type InputKey = { path: string; source?: Exclude<InputSource, "file">; exclude?: string };
type Entry =
  | { kind: "begin" | "end" | "incomplete" }
  | ({ kind: "read"; digest: string } & InputKey)
  | { kind: "write"; path: string }
  | EnvironmentEntry;

type Input = { key: InputKey; digest: string; snapshot: () => string | undefined };
type Operation = (...args: unknown[]) => unknown;

type Entries = Pick<fs.Dirent, "isDirectory" | "isSymbolicLink" | "isFile" | "isBlockDevice" |
  "isCharacterDevice" | "isFIFO" | "isSocket">;

function fileKind(entry: Entries): keyof typeof listingKinds {
  if (entry.isDirectory()) return "directory";
  if (entry.isSymbolicLink()) return "link";
  if (entry.isFile()) return "file";
  if (entry.isBlockDevice()) return "block";
  if (entry.isCharacterDevice()) return "character";
  if (entry.isFIFO()) return "fifo";
  if (entry.isSocket()) return "socket";
  return "other";
}

function optionValue(options: unknown, name: string): unknown {
  try {
    for (let owner = options; typeof owner === "object" && owner !== null; owner = Object.getPrototypeOf(owner)) {
      if (types.isProxy(owner)) return unknownOption;
      const property = Object.getOwnPropertyDescriptor(owner, name);
      if (property) return "value" in property ? property.value as unknown : unknownOption;
    }
  } catch {
    return unknownOption;
  }
  return undefined;
}

function installInputCapture(journal: string): void {
  const { closeSync, fstatSync, lstatSync, openSync, readdirSync, readlinkSync, readSync, statSync, writeSync } = fs;
  const realpath = fs.realpathSync.native;
  const { O_APPEND, O_CREAT, O_EXCL, O_NOCTTY, O_NOFOLLOW, O_NONBLOCK, O_RDONLY, O_WRONLY } = fs.constants;
  const producer = { pid: process.pid, thread: workers.threadId };
  let journalFd: number | undefined;
  let lost = false;
  const lose = () => {
    if (lost) return;
    lost = true;
    try {
      closeSync(openSync(`${journal}.lost`, O_WRONLY | O_CREAT | O_EXCL, 0o600));
    } catch {
      // Telemetry failures must not change the original operation.
    }
  };
  try {
    if (!lstatSync(journal).isFile()) throw new Error("Expected an input journal");
    journalFd = openSync(journal, O_WRONLY | O_APPEND | O_NOFOLLOW | O_NONBLOCK);
    if (!fstatSync(journalFd).isFile()) throw new Error("Expected an input journal");
  } catch {
    lose();
    if (journalFd !== undefined) {
      try { closeSync(journalFd); } catch { /* The journal is already marked lost. */ }
    }
    return;
  }

  const fd = journalFd;
  let ended = false;
  let pendingStreams = 0;
  const record = (entry: Entry) => {
    if (lost) return;
    if (ended) {
      lose();
      return;
    }
    try {
      const bytes = Buffer.from(JSON.stringify({ ...entry, ...producer }) + "\n");
      if (writeSync(fd, bytes) !== bytes.length) lose();
    } catch {
      lose();
    }
  };

  record({ kind: "begin" });
  process.once("exit", () => {
    if (pendingStreams !== 0) markIncomplete();
    record({ kind: "end" });
    ended = true;
    try { closeSync(fd); } catch { lose(); }
  });

  let incomplete = false;
  function markIncomplete(): void {
    if (incomplete) return;
    incomplete = true;
    record({ kind: "incomplete" });
  }

  const journalDirectory = tryRealpath(dirname(journal)) ?? dirname(journal);

  function tryRealpath(path: string): string | undefined {
    try { return realpath(path); } catch { return undefined; }
  }

  function ownedByRunner(path: string, followFinal: boolean): boolean {
    const parent = tryRealpath(dirname(path));
    const candidate = (followFinal ? tryRealpath(path) : undefined) ?? (parent && join(parent, basename(path)));
    return candidate !== undefined && (candidate === journalDirectory || candidate.startsWith(journalDirectory + sep));
  }

  function requestedPath(target: unknown): string | undefined {
    let path: string;
    if (typeof target === "string") path = target;
    else if (target instanceof URL) path = fileURLToPath(target);
    else if (Buffer.isBuffer(target)) {
      path = target.toString();
      if (!target.equals(Buffer.from(path))) return undefined;
    } else return undefined;
    if (path === "" || path.includes("\0")) return undefined;
    if (process.platform === "win32") {
      if (/^[a-z]:/i.test(path) && !isAbsolute(path)) return undefined;
      if (/^[\\/](?![\\/])/.test(path)) {
        const drive = /^[a-z]:/i.exec(process.cwd())?.[0];
        return drive === undefined ? undefined : drive + path;
      }
    }
    if (isAbsolute(path)) return path;
    // The kernel resolves parent components after following any symlinks.
    return `${process.cwd()}${sep}${path}`;
  }

  function watchedPath(target: unknown, followFinal = true): string | undefined {
    if (lost || !nodeInputTrackingEnabled()) return undefined;
    try {
      const path = requestedPath(target);
      if (path === undefined) markIncomplete();
      else if (!ownedByRunner(path, followFinal)) return path;
    } catch {
      markIncomplete();
    }
    return undefined;
  }

  function streamStamp(file: number): fs.BigIntStats | undefined {
    const metadata = fstatSync(file, { bigint: true });
    return metadata.isFile() ? metadata : undefined;
  }

  function sameStreamStamp(first: fs.BigIntStats, second: fs.BigIntStats | undefined): boolean {
    return second !== undefined && first.dev === second.dev && first.ino === second.ino &&
      first.ctimeNs === second.ctimeNs && first.mtimeNs === second.mtimeNs && first.size === second.size;
  }

  function digestFile(file: number, metadata: fs.BigIntStats): string | undefined {
    const size = Number(metadata.size);
    if (!Number.isSafeInteger(size)) return undefined;
    const hash = createHash("sha256");
    const chunk = Buffer.allocUnsafe(64 * 1024);
    let position = 0;
    while (position < size) {
      // Positional reads do not advance the stream's descriptor.
      const count = readSync(file, chunk, 0, Math.min(chunk.length, size - position), position);
      if (count === 0) return undefined;
      hash.update(chunk.subarray(0, count));
      position += count;
    }
    if (readSync(file, chunk, 0, 1, position) !== 0 || !sameStreamStamp(metadata, streamStamp(file))) return undefined;
    return hash.digest("hex");
  }

  function digest(path: string): string | undefined {
    let input: number | undefined;
    try {
      if (!statSync(path).isFile()) return undefined;
      input = openSync(path, O_RDONLY | O_NONBLOCK | O_NOCTTY);
      const metadata = streamStamp(input);
      return metadata === undefined ? undefined : digestFile(input, metadata);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException)?.code;
      return code === "ENOENT" || code === "ENOTDIR" ? "missing" : undefined;
    } finally {
      if (input !== undefined) {
        try { closeSync(input); } catch { markIncomplete(); }
      }
    }
  }

  function metadataDigest(path: string, follow: boolean): string | undefined {
    try {
      const metadata = (follow ? statSync : lstatSync)(path, { bigint: true });
      const hash = createHash("sha256");
      if (metadata.isSymbolicLink()) {
        return hash.update("link\0").update(readlinkSync(path, { encoding: "buffer" })).digest("hex");
      }
      if (metadata.isFile()) {
        const content = digest(path);
        if (content === undefined || content === "missing") return undefined;
        const mode = process.platform === "win32" ? 0 : metadata.mode;
        return hash.update(`file\0${mode}\0${metadata.size}\0${content}`).digest("hex");
      }
      return hash.update(fileKind(metadata)).digest("hex");
    } catch (error) {
      const code = (error as NodeJS.ErrnoException)?.code;
      return code === "ENOENT" || code === "ENOTDIR" ? "missing" : undefined;
    }
  }

  function directoryDigest(path: string, recursive: boolean, followsLinks: boolean): string | undefined {
    const pending = [{ path, relative: "" }];
    const names: Buffer[] = [];
    for (const directory of pending) {
      let entries: fs.Dirent<Buffer>[];
      try {
        if (directory.relative !== "" && !lstatSync(directory.path).isDirectory()) return undefined;
        entries = readdirSync(directory.path, { encoding: "buffer", withFileTypes: true });
      } catch (error) {
        if (directory.relative !== "") return undefined;
        const code = (error as NodeJS.ErrnoException)?.code;
        return code === "ENOENT" ? "missing" : code === "ENOTDIR" ? "not_directory" : undefined;
      }
      const parent = tryRealpath(directory.path);
      if (parent === undefined) return undefined;
      for (const entry of entries) {
        const name = entry.name.toString();
        if (!entry.name.equals(Buffer.from(name))) return undefined;
        if (join(parent, name) === journalDirectory) continue;
        const relative = directory.relative === "" ? name : `${directory.relative}/${name}`;
        const kind = listingKinds[fileKind(entry)];
        names.push(Buffer.from(`${relative}\0${kind}\0`));
        // Keep the requested path spelling for kernel resolution of symlink/.. components.
        const child = `${directory.path}${sep}${name}`;
        if (recursive && kind === "d") pending.push({ path: child, relative });
        // A link can begin resolving to a directory without changing this listing.
        if (recursive && followsLinks && kind === "l") return undefined;
      }
    }
    const hash = createHash("sha256");
    for (const name of names.sort(Buffer.compare)) hash.update(name);
    return hash.digest("hex");
  }

  function observe(path: string, source: InputSource = "file", followsLinks = false): Input | undefined {
    const key: InputKey = { path };
    if (source !== "file") key.source = source;
    if (source === "dir" || source === "dirs") key.exclude = journalDirectory;
    const snapshot = () => {
      switch (source) {
        case "file": return digest(path);
        case "stat":
        case "lstat": return metadataDigest(path, source === "stat");
        case "dir":
        case "dirs": return directoryDigest(path, source === "dirs", followsLinks);
      }
    };
    const observed = snapshot();
    if (observed === undefined) markIncomplete();
    else {
      record({ kind: "read", ...key, digest: observed });
      return { key, digest: observed, snapshot };
    }
    return undefined;
  }

  function verify(input: Input | undefined): void {
    if (input === undefined) return;
    const after = input.snapshot();
    if (after === undefined) markIncomplete();
    else if (after !== input.digest) {
      record({ kind: "read", ...input.key, digest: after });
    }
  }

  function completedWrite(path: string): void {
    record({ kind: "write", path });
    const real = tryRealpath(path);
    if (real !== undefined && real !== path) record({ kind: "write", path: real });
  }

  function read(target: unknown, source: InputSource = "file"): Input | undefined {
    const path = watchedPath(target, source !== "lstat");
    return path === undefined ? undefined : observe(path, source);
  }

  function startWrite(target: unknown, options: unknown, append: boolean): string | undefined {
    const path = watchedPath(target);
    if (path === undefined) return undefined;
    const flag = optionValue(options, "flag");
    if (flag === unknownOption) markIncomplete();
    else if (append || flagKeepsContents(flag)) observe(path);
    return path;
  }

  function flagKeepsContents(flag: unknown): boolean {
    if (typeof flag === "number") return (flag & fs.constants.O_TRUNC) === 0;
    return typeof flag === "string" && /^(?:[ar]|s[ar]|xa)/.test(flag);
  }

  function exclusiveCreate(flag: unknown): boolean {
    if (typeof flag === "number") return (flag & (O_EXCL | O_CREAT)) === (O_EXCL | O_CREAT);
    return typeof flag === "string" && flag.includes("x");
  }

  function wrapSync(original: Operation, capture: (args: unknown[]) => (ok: boolean) => void): Operation {
    return new Proxy(original, {
      apply(target, receiver, args) {
        const complete = capture(args);
        let ok = false;
        try {
          const result = Reflect.apply(target, receiver, args);
          ok = true;
          return result;
        } finally {
          complete(ok);
        }
      },
    });
  }

  function wrapCallback(original: Operation, capture: (args: unknown[]) => (ok: boolean) => void): Operation {
    return new Proxy(original, {
      apply(target, receiver, args) {
        const callback = args.at(-1);
        if (typeof callback !== "function") return Reflect.apply(target, receiver, args);
        const complete = capture(args);
        args[args.length - 1] = function (this: unknown, ...results: unknown[]) {
          complete(results[0] == null);
          return Reflect.apply(callback, this, results);
        };
        return Reflect.apply(target, receiver, args);
      },
    });
  }

  function wrapPromise(original: Operation, capture: (args: unknown[]) => (ok: boolean) => void): Operation {
    return new Proxy(original, {
      apply(target, receiver, args) {
        const complete = capture(args);
        const promise = Reflect.apply(target, receiver, args) as Promise<unknown>;
        return promise.then((value) => {
          complete(true);
          return value;
        }, (error: unknown) => {
          complete(false);
          throw error;
        });
      },
    });
  }

  const readCapture = (source: "file" | "stat" | "lstat") => (args: unknown[]) => {
    const input = read(args[0], source);
    return () => verify(input);
  };
  const listingCapture = (mayFollowLinks: boolean) => (args: unknown[]) => {
    const path = watchedPath(args[0]);
    let input: Input | undefined;
    if (path !== undefined) {
      const recursive = optionValue(args[1], "recursive");
      const separators = process.platform === "win32" ? /[/\\]/ : "/";
      // Native recursive directory APIs can normalize child paths after opening the requested root.
      if (recursive === unknownOption || (recursive === true && path.split(separators).includes(".."))) markIncomplete();
      else input = observe(path, recursive === true ? "dirs" : "dir", mayFollowLinks);
    }
    return () => verify(input);
  };
  const writeCapture = (append: boolean) => (args: unknown[]) => {
    const path = startWrite(args[0], args[2], append);
    return (ok: boolean) => {
      if (ok && path !== undefined) completedWrite(path);
    };
  };

  function streamPath(args: unknown[], writing: boolean): string | undefined {
    if (lost || !nodeInputTrackingEnabled()) return undefined;
    const descriptor = optionValue(args[1], "fd");
    const custom = optionValue(args[1], "fs");
    const flags = optionValue(args[1], "flags");
    const knownFlags = flags == null || (writing ? typeof flags === "string" || typeof flags === "number"
      : (typeof flags === "string" && /^(r|rs|sr)\+?$/.test(flags)) ||
        (typeof flags === "number" && (flags & (O_WRONLY | fs.constants.O_RDWR | O_CREAT | fs.constants.O_TRUNC)) === 0));
    if (descriptor != null || custom != null || !knownFlags) {
      markIncomplete();
      return undefined;
    }
    return watchedPath(args[0], !writing || !exclusiveCreate(flags));
  }

  function pendingStream(): () => boolean {
    pendingStreams++;
    let finished = false;
    return () => {
      if (finished) return false;
      finished = true;
      pendingStreams--;
      return true;
    };
  }

  function missingStreamInputs(path: string): (Input | undefined)[] {
    // A missing stream with an absent parent can fail differently when that parent
    // becomes a regular file. Also track a dangling final link without following it.
    const inputs = [read(path, "lstat")];
    for (let parent = dirname(path);; parent = dirname(parent)) {
      inputs.push(read(parent, "stat"));
      if (parent === dirname(parent)) break;
    }
    return inputs;
  }

  function streamPathMatches(stream: fs.ReadStream | fs.WriteStream, path: string): boolean {
    try { return requestedPath(optionValue(stream, "path")) === path; } catch { return false; }
  }

  function missingOpenMatches(stream: fs.ReadStream, path: string, code: string | undefined): boolean {
    if ((code !== "ENOENT" && code !== "ENOTDIR") || !streamPathMatches(stream, path)) return false;
    try { statSync(path); } catch (error) { return (error as NodeJS.ErrnoException)?.code === code; }
    return false;
  }

  function watchReadStream(stream: fs.ReadStream, input: Input, dependencies: (Input | undefined)[]): void {
    const finish = pendingStream();
    let stamp: fs.BigIntStats | undefined;
    let descriptor: number | undefined;
    stream.prependOnceListener("open", (file: number) => {
      try {
        descriptor = file;
        stamp = streamStamp(file);
        if (stamp === undefined || !streamPathMatches(stream, input.key.path) ||
            !sameStreamStamp(stamp, statSync(input.key.path, { bigint: true }))) {
          markIncomplete();
          return;
        }
        const observed = digestFile(file, stamp);
        if (observed === undefined) markIncomplete();
        else if (observed !== input.digest) record({ kind: "read", ...input.key, digest: observed });
      } catch {
        markIncomplete();
      }
    });
    const complete = (descriptorOpen: boolean) => {
      if (!finish()) return;
      verify(input);
      for (const dependency of dependencies) verify(dependency);
      if (stamp === undefined) {
        if (descriptorOpen) markIncomplete();
        return;
      }
      if (descriptorOpen ? optionValue(stream, "fd") !== descriptor : stream.bytesRead !== 0) {
        markIncomplete();
        return;
      }
      try {
        const latest = descriptorOpen && descriptor !== undefined
          ? streamStamp(descriptor)
          : statSync(input.key.path, { bigint: true });
        if (!sameStreamStamp(stamp, latest)) markIncomplete();
      } catch {
        markIncomplete();
      }
    };
    stream.prependOnceListener("end", () => complete(true));
    stream.prependOnceListener("close", () => complete(false));
    stream.prependOnceListener(errorMonitor, (error: NodeJS.ErrnoException) => {
      complete(false);
      // A consistent failed open is evidence that the path was missing.
      if (stamp !== undefined || input.digest !== "missing" || !missingOpenMatches(stream, input.key.path, error?.code)) {
        markIncomplete();
      }
    });
  }

  function watchWriteStream(
    stream: fs.WriteStream,
    path: string,
    prior: Input | undefined,
    exclusive: Input | undefined,
    replaces: boolean,
  ): void {
    const finish = pendingStream();
    let opened: fs.BigIntStats | undefined;
    let descriptor: number | undefined;
    stream.prependOnceListener("open", (file: number) => {
      try {
        opened = streamStamp(file);
        if (opened === undefined || !streamPathMatches(stream, path) ||
            !sameStreamStamp(opened, statSync(path, { bigint: true })) ||
            (exclusive !== undefined && exclusive.digest !== "missing")) {
          markIncomplete();
          return;
        }
        descriptor = file;
        verify(prior);
      } catch {
        markIncomplete();
      }
    });
    stream.prependOnceListener("finish", () => {
      if (!finish()) return;
      try {
        const current = statSync(path, { bigint: true });
        if (descriptor === undefined || optionValue(stream, "fd") !== descriptor ||
            opened === undefined || current.dev !== opened.dev || current.ino !== opened.ino) markIncomplete();
        else if (replaces || stream.bytesWritten > 0 || prior?.digest === "missing" ||
                 exclusive?.digest === "missing") completedWrite(path);
      } catch {
        markIncomplete();
      }
    });
    const failed = () => { if (finish()) markIncomplete(); };
    stream.prependOnceListener("close", failed);
    stream.prependOnceListener(errorMonitor, () => {
      finish();
      markIncomplete();
    });
  }

  const wrap = <T>(operation: T, wrapping: (fn: Operation) => Operation): T =>
    wrapping(operation as Operation) as T;
  const fileReads = [
    ["readFileSync", "readFile", readCapture("file")],
    ["statSync", "stat", readCapture("stat")],
    ["lstatSync", "lstat", readCapture("lstat")],
    ["readdirSync", "readdir", listingCapture(true)],
    ["opendirSync", "opendir", listingCapture(false)],
  ] as const;
  for (const [sync, callback, capture] of fileReads) {
    Object.assign(fs, {
      [sync]: wrap(fs[sync], (fn) => wrapSync(fn, capture)),
      [callback]: wrap(fs[callback], (fn) => wrapCallback(fn, capture)),
    });
    Object.assign(fs.promises, { [callback]: wrap(fs.promises[callback], (fn) => wrapPromise(fn, capture)) });
  }
  fs.writeFileSync = wrap(fs.writeFileSync, (fn) => wrapSync(fn, writeCapture(false)));
  fs.writeFile = wrap(fs.writeFile, (fn) => wrapCallback(fn, writeCapture(false)));
  fs.promises.writeFile = wrap(fs.promises.writeFile, (fn) => wrapPromise(fn, writeCapture(false)));
  fs.appendFileSync = wrap(fs.appendFileSync, (fn) => wrapSync(fn, writeCapture(true)));
  fs.appendFile = wrap(fs.appendFile, (fn) => wrapCallback(fn, writeCapture(true)));
  fs.promises.appendFile = wrap(fs.promises.appendFile, (fn) => wrapPromise(fn, writeCapture(true)));

  fs.createReadStream = new Proxy(fs.createReadStream, {
    apply(target, receiver, args: [unknown, unknown]) {
      const path = streamPath(args, false);
      const input = path === undefined ? undefined : observe(path);
      const dependencies = input?.digest === "missing" ? missingStreamInputs(input.key.path) : [];
      const flags = optionValue(args[1], "flags");
      if (path !== undefined && flags != null && flags !== "r") {
        dependencies.push(observe(path, "stat"), observe(path, "lstat"));
      }
      const stream = Reflect.apply(target, receiver, args) as fs.ReadStream;
      if (input !== undefined) watchReadStream(stream, input, dependencies);
      return stream;
    },
  });
  fs.createWriteStream = new Proxy(fs.createWriteStream, {
    apply(target, receiver, args: [unknown, unknown]) {
      const path = streamPath(args, true);
      const flags = optionValue(args[1], "flags");
      const exclusive = exclusiveCreate(flags);
      const absent = path !== undefined && exclusive ? observe(path, "lstat") : undefined;
      // Node uses "w" for omitted flags, but null converts to O_RDONLY.
      const retains = flags === null || flagKeepsContents(flags);
      const prior = path !== undefined && !exclusive && retains ? observe(path) : undefined;
      const stream = Reflect.apply(target, receiver, args) as fs.WriteStream;
      if (path !== undefined) watchWriteStream(stream, path, prior, absent, !retains);
      return stream;
    },
  });

  const resolutionInputs: Input[] = [];
  const resolution = captureResolutionInputs((path, source) => {
    const watched = watchedPath(path, source !== "lstat");
    if (watched !== undefined) {
      const snapshot = observe(watched, source, source === "dirs");
      if (snapshot !== undefined) resolutionInputs.push(snapshot);
    }
  }, markIncomplete);
  process.prependOnceListener("exit", () => {
    for (const input of resolutionInputs) verify(input);
  });
  registerHooks({
    resolve(specifier, context, nextResolve) {
      resolution.before(specifier, context);
      let url: string | undefined;
      try {
        const result = nextResolve(specifier, context);
        url = result.url;
        return result;
      } finally {
        resolution.after(specifier, context, url);
      }
    },
    load(url, context, nextLoad) {
      const input = url.startsWith("file:") ? read(new URL(url)) : undefined;
      try { return nextLoad(url, context); } finally { verify(input); }
    },
  });

  // These modules loaded before the file hooks. Their contents also govern the journal.
  for (const module of [import.meta.url, "./node-input-env.ts", "./node-input-resolution.ts", "./node-input-scope.ts"]) {
    read(new URL(module, import.meta.url));
  }
  installWorkerPropagation(journal);
  installEnvironmentCapture(record, markIncomplete);
  syncBuiltinESMExports();
}

function installWorkerPropagation(journal: string): void {
  // Node's eval workers honor --require but skip --import.
  const flag = `--require=${fileURLToPath(import.meta.url)}`;
  workers.Worker = new Proxy(workers.Worker, {
    construct(target, args, newTarget) {
      const options = args[1] as workers.WorkerOptions | undefined;
      if (options !== undefined && (options === null || typeof options !== "object")) {
        return Reflect.construct(target, args, newTarget);
      }
      const forwardedOptions = new Proxy({}, {
        get(_, key) {
          const value: unknown = options === undefined ? undefined : Reflect.get(options, key);
          if (key !== "execArgv") return value;
          const execArgv = value || process.execArgv;
          return Array.isArray(execArgv) && !execArgv.includes(flag) ? [flag, ...execArgv] : execArgv;
        },
      });
      const inherited = workers.getEnvironmentData(workerContext);
      workers.setEnvironmentData(workerContext, journal);
      try {
        return Reflect.construct(target, [args[0], forwardedOptions, ...args.slice(2)], newTarget);
      } finally {
        workers.setEnvironmentData(workerContext, inherited);
      }
    },
  });
}
