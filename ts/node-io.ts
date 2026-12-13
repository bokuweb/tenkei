import { AsyncLocalStorage } from "node:async_hooks";
import childProcess from "node:child_process";
import dgram from "node:dgram";
import dns from "node:dns";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import type { CreateReadStreamOptions, FileHandle, ReadableWebStreamOptions } from "node:fs/promises";
import https from "node:https";
import { registerHooks, syncBuiltinESMExports } from "node:module";
import net from "node:net";
import { createInterface } from "node:readline";
import { ReadableStream, ReadableStreamBYOBReader } from "node:stream/web";
import tls from "node:tls";
import { setImmediate } from "node:timers/promises";
import { getCallSites, promisify } from "node:util";
import threads from "node:worker_threads";
import { Descriptors, byteView, descriptorOps, digest, fileRead, fileVector } from "./node-descriptor.ts";
import { Watchers } from "./node-watch.ts";
import { Directories } from "./node-directory.ts";
import { trackDriverSignals } from "./node-io-signals.ts";
import { trackDriverTimers } from "./node-io-timers.ts";
import { launchWorker } from "./node-worker.ts";
import {
  IOReplayError, recordSession, replaySession, type CallbackFailureMapper, type IOContext,
  type IOOptions, type IOCodec, type IOTape, type Session,
} from "./io-session.ts";
import { Channels } from "./node-channel.ts";
import { connectSocket, connectTLS, listenServer } from "./node-socket.ts";
import { createDatagram } from "./node-datagram.ts";
import { launchChild, supportPromisify } from "./node-child.ts";

type Driver<T> = (io: IOContext) => T | PromiseLike<T>;
type Style = "sync" | "promise" | "callback";
const files = new Set([
  "access", "appendFile", "chmod", "chown", "copyFile", "cp", "exists", "lchmod", "lchown",
  "glob", "link", "lstat", "lutimes", "mkdir", "mkdtemp", "readFile", "readdir", "readlink", "realpath",
  "rename", "rm", "rmdir", "stat", "statfs", "symlink", "truncate", "unlink", "utimes", "writeFile",
]);
const predicates = ["isFile", "isDirectory", "isSymbolicLink", "isBlockDevice",
  "isCharacterDevice", "isFIFO", "isSocket"] as const;

function describe(item: fs.Stats | fs.Dirent) {
  const kind = predicates.find(name => item[name]());
  const fields = { ...item };
  if ("atimeMs" in item) {
    Object.assign(fields, { atime: item.atime, mtime: item.mtime, ctime: item.ctime, birthtime: item.birthtime });
  }
  return { kind, fields: Object.fromEntries(Object.entries(fields)) };
}

function restore(data: unknown, prototype: object) {
  if (!data || typeof data !== "object" || !("kind" in data) || !("fields" in data)
      || !data.fields || typeof data.fields !== "object") throw new Error("Invalid file metadata");
  const restored = Object.setPrototypeOf(data.fields, prototype);
  for (const name of predicates) Object.defineProperty(restored, name, { value: () => data.kind === name });
  return restored;
}

function fileCodec(name: string, args: unknown[]): IOCodec<unknown> | undefined {
  if (name === "stat" || name === "lstat") return {
    encode: item => item && describe(item as fs.Stats),
    decode: data => data && restore(data, fs.Stats.prototype),
  };
  if (name === "statfs") return { encode: item => ({ ...item as object }), decode: data => data };
  const options = args[1];
  if ((name === "readdir" || name === "glob") && options && typeof options === "object" && "withFileTypes" in options && options.withFileTypes) {
    return {
      encode: items => (items as fs.Dirent[]).map(describe),
      decode: data => (data as unknown[]).map(item => restore(item, fs.Dirent.prototype)),
    };
  }
}

type Handles = Map<() => Promise<void>, Promise<void> | undefined>;
const active = new AsyncLocalStorage<{ session: Session; handles: Handles; channels: Channels }>();

type Done<T> = (error: NodeJS.ErrnoException | null, result?: T) => void;

function streamFileSystem(io: Session) {
  function operation<T>(name: string, input: unknown[], start: (done: Done<T>) => void, callback: Done<T>) {
    const call = io.call("stream." + name, input, () => active.exit(() => new Promise<T>((resolve, reject) =>
      start((error, value) => error ? reject(error) : resolve(value as T)))));
    io.callback(() => call.then(value => callback(null, value), callback));
  }
  return {
    open(path: fs.PathLike, flags: string, mode: number, callback: Done<number>) {
      operation("open", [path, flags, mode], done => fs.open(path, flags, mode, done), callback);
    },
    close(fd: number, callback: Done<void>) {
      operation("close", [fd], done => fs.close(fd, done), callback);
    },
    fsync(fd: number, callback: Done<void>) {
      operation("fsync", [fd], done => fs.fsync(fd, done), callback);
    },
    read(fd: number, buffer: Buffer, offset: number, length: number, position: number | null,
      callback: (error: NodeJS.ErrnoException | null, count: number, data: Buffer) => void) {
      operation<Buffer>("read", [fd, offset, length, position], done => {
        fs.read(fd, buffer, offset, length, position, (error, count) =>
          done(error, Buffer.from(buffer.subarray(offset, offset + count))));
      }, (error, bytes) => {
        if (error || !bytes) return callback(error, 0, buffer);
        bytes.copy(buffer, offset);
        return callback(null, bytes.length, buffer);
      });
    },
    write(fd: number, buffer: Buffer, offset: number, length: number, position: number | null,
      callback: Done<number>) {
      operation("write", [fd, buffer.subarray(offset, offset + length), position],
        done => fs.write(fd, buffer, offset, length, position, done), callback);
    },
    writev(fd: number, buffers: Buffer[], position: number | null, callback: Done<number>) {
      operation("writev", [fd, buffers, position], done => fs.writev(fd, buffers, position, done), callback);
    },
  };
}

type FileStream = fs.ReadStream | fs.WriteStream;
const fileHandles = new WeakMap<FileHandle, { session: Session; streams: Set<FileStream>; live?: FileHandle }>();

function handleFileSystem(io: Session, file: FileHandle) {
  return {
    close(_fd: number, done: Done<void>) {
      io.callback(() => file.close().then(() => done(null), done));
    },
    fsync(_fd: number, done: Done<void>) {
      io.callback(() => file.sync().then(() => done(null), done));
    },
    read(_fd: number, buffer: Buffer, offset: number, length: number, position: number | null,
      done: (error: NodeJS.ErrnoException | null, count: number, output: Buffer) => void) {
      io.callback(() => file.read(buffer, offset, length, position).then(
        result => done(null, result.bytesRead, buffer), error => done(error, 0, buffer)));
    },
    write(_fd: number, buffer: Buffer, offset: number, length: number, position: number | null, done: Done<number>) {
      io.callback(() => file.write(buffer, offset, length, position).then(result => done(null, result.bytesWritten), done));
    },
    writev(_fd: number, buffers: Buffer[], position: number | null, done: Done<number>) {
      io.callback(() => file.writev(buffers, position ?? undefined).then(result => done(null, result.bytesWritten), done));
    },
  };
}

function fileParams(key: string, params: unknown[], index = 0) {
  if ((key === "writeFile" || key === "appendFile") && ArrayBuffer.isView(params[index])) {
    const input = params.slice();
    input[index] = byteView(params[index]);
    return input;
  }
  return params;
}

const handleMethods = new Set([
  "appendFile", "chmod", "chown", "datasync", "readFile", "stat", "sync",
  "truncate", "utimes", "writeFile",
]);

function fileWebStream(io: Session, file: FileHandle, live: FileHandle | undefined, autoClose: boolean) {
  const fd = file.fd;
  let ended = false;
  let reader: ReadableStreamBYOBReader | undefined;
  let finish: () => void;
  const stream = new ReadableStream({
    type: "bytes",
    autoAllocateChunkSize: 16384,
    start(controller) {
      finish = () => {
        if (ended) return;
        ended = true;
        const request = controller.byobRequest;
        controller.close();
        request?.respond(0);
      };
    },
    async pull(controller) {
      const request = controller.byobRequest!;
      const view = request.view!;
      try {
        const size = view.byteLength;
        const bytes = await io.call("file.web.read", [fd, size], async () => {
          const { buffer, bytesRead } = await live!.read(Buffer.allocUnsafe(size));
          return buffer.subarray(0, bytesRead);
        });
        if (ended) return;
        if (!(bytes instanceof Uint8Array) || bytes.byteLength > size) return io.unsupported("invalid Web stream read");
        if (!bytes.length) {
          finish();
          if (autoClose) await file.close();
          return;
        }
        new Uint8Array(view.buffer, view.byteOffset, size).set(bytes);
        request.respond(bytes.length);
      } catch (error) {
        ended = true;
        throw error;
      }
    },
    async cancel(reason) {
      if (ended) return;
      ended = true;
      io.sync("file.web.cancel", [fd, reason], () => {}, digest);
      if (autoClose) await file.close();
    },
  });
  stream.getReader = new Proxy(stream.getReader, {
    apply(get, receiver, args) {
      const next = Reflect.apply(get, receiver, args);
      if (receiver === stream) reader = next instanceof ReadableStreamBYOBReader ? next : undefined;
      return next;
    },
  });
  function close() {
    if (ended) return;
    if (!reader || !stream.locked) return finish();
    ended = true;
    void reader.cancel().catch(() => {
      ended = false;
      finish();
    });
  }
  return { stream, close };
}

async function openFile(io: Session, args: unknown[], open: () => Promise<FileHandle>, handles: Handles) {
  let handle: FileHandle | undefined;
  const fd = await io.call("fs.promises.open", args, async () => {
    handle = await open();
    return handle.fd;
  });
  const cleanup = async () => { await handle?.close(); };
  handles.set(cleanup, undefined);
  const streams = new Set<FileStream>();
  let web: ReturnType<typeof fileWebStream> | undefined;
  let closing: Promise<void> | undefined;
  function close() {
    if (closing) return closing;
    closing = io.call("file.close", fd, cleanup).then(() => { handles.delete(cleanup); });
    handles.set(cleanup, closing);
    for (const stream of streams) stream.destroy();
    streams.clear();
    web?.close();
    file.emit("close");
    return closing;
  }
  const target = Object.assign(new EventEmitter(), {
    close,
    [Symbol.asyncDispose]: () => io.failed ? cleanup() : close(),
  });
  const file = new Proxy(target, {
    get(target, key) {
      if (key === "then") return undefined;
      if (key === "fd") return closing ? -1 : fd;
      if (key === "readableWebStream") return (options: ReadableWebStreamOptions = {}) => {
        io.sync("file.readableWebStream", [fd, options], () => {}, digest);
        if (closing || web) {
          throw Object.assign(new Error("Invalid state: The FileHandle is " + (closing ? "closed" : "locked")),
            { code: "ERR_INVALID_STATE" });
        }
        const { autoClose = false } = options;
        if (typeof autoClose !== "boolean") return io.unsupported("file.readableWebStream autoClose");
        web = fileWebStream(io, file, handle, autoClose);
        return web.stream;
      };
      if (key === "readLines") return (options?: CreateReadStreamOptions) => {
        io.sync("file.readLines", [fd, options && { ...options, signal: options.signal?.aborted }], () => {}, digest);
        return createInterface({ input: file.createReadStream(options), crlfDelay: Infinity });
      };
      if (key === "createReadStream" || key === "createWriteStream") return (options?: object) =>
        fs[key]("", { ...options, fd: file });
      if (Reflect.has(target, key)) return Reflect.get(target, key);
      if (key === "readv" || key === "writev") return (...args: unknown[]) =>
        fileVector(io, key, fd, args, () => Reflect.apply(handle![key], handle, args));
      if (key === "read") return async (...args: unknown[]) => {
        const { buffer, bytes: target, offset, length, position } = fileRead(io, args);
        const bytes = await io.call("file.read", [fd, offset, length, position], async () => {
          const { bytesRead } = await handle!.read(target, offset, length, position);
          return Buffer.from(target.subarray(offset, offset + bytesRead));
        });
        target.set(bytes, offset);
        return { buffer, bytesRead: bytes.length };
      };
      if (key === "write") return async (buffer: string | ArrayBufferView, ...options: unknown[]) => {
        const data = ArrayBuffer.isView(buffer) ? byteView(buffer) : buffer;
        const bytesWritten = await io.call("file.write", [fd, data, ...options], async () => {
          const result = await Reflect.apply(handle!.write, handle, [buffer, ...options]);
          return result.bytesWritten;
        });
        return { buffer, bytesWritten };
      };
      if (typeof key !== "string" || !handleMethods.has(key)) return io.unsupported("file." + String(key));
      return (...params: unknown[]) => io.call("file." + key, [fd, ...fileParams(key, params)],
        () => active.exit(() => Reflect.apply(Reflect.get(handle!, key), handle, params)), fileCodec(key, params));
    },
  }) as unknown as FileHandle & EventEmitter;
  fileHandles.set(file, { session: io, streams, live: handle });
  return file;
}

export type NodeIOOptions = IOOptions & { workerMemory?: "messages" };

async function withNodeIO<T>(io: Session, driver: Driver<T>, options: NodeIOOptions,
  onCallbackFailure?: CallbackFailureMapper<T>) {
  const shared = options.workerMemory === "messages" ? new WeakSet<SharedArrayBuffer>() : undefined;
  const undo: (() => void)[] = [];
  const channels = new Channels();
  const tlsServers = new WeakMap<net.Server, tls.TlsOptions>();
  const descriptors = new Descriptors();
  const watchers = new Watchers(io, channels, action => active.exit(action), fileCodec("stat", [])!);
  const directories = new Directories(io, action => active.exit(action), {
    encode: value => value && describe(value),
    decode: data => data === null ? null : restore(data, fs.Dirent.prototype) as fs.Dirent,
  });
  const handles: Handles = new Map();
  const hooks = registerHooks({
    resolve: (id, context, next) => active.exit(() => next(id, context)),
    load: (url, context, next) => active.exit(() => next(url, context)),
  });

  function install(owner: object, key: string, style: Style, name: string, supported: boolean) {
    const original = Reflect.get(owner, key);
    if (typeof original !== "function") return;
    const wrapped = function(this: unknown, ...args: unknown[]) {
      const invoke = () => Reflect.apply(original, this, args);
      const context = active.getStore();
      if (!context) return invoke();
      const { session } = context;
      if ((owner === tls || owner === https) && key === "createServer") {
        const server = active.exit(invoke) as tls.Server;
        tlsServers.set(server, typeof args[0] === "object" ? { ...args[0] } : {});
        return server;
      }
      if (owner === tls) {
        return connectTLS(session, context.channels, args,
          params => active.exit(() => Reflect.apply(original, this, params) as tls.TLSSocket));
      }
      if (owner === dgram) {
        return createDatagram(session, context.channels, args,
          options => active.exit(() => Reflect.apply(original, this, [options]) as dgram.Socket));
      }
      if (owner === net.Server.prototype) {
        return listenServer(session, context.channels, this as net.Server, args,
          (listener, params) => active.exit(() => Reflect.apply(original, listener, params)), tlsServers.get(this as net.Server));
      }
      if (owner === net.Socket.prototype) {
        return connectSocket(session, context.channels, this as net.Socket, args,
          (peer, params) => active.exit(() => Reflect.apply(original, peer, params)));
      }
      if (key === "realpathSync" && getCallSites(2)[1]?.scriptName.startsWith("node:internal/modules/")) {
        return active.exit(invoke);
      }
      if (key === "createReadStream" || key === "createWriteStream") {
        const options = typeof args[1] === "string" ? { encoding: args[1] } : args[1] ?? {};
        if (typeof options !== "object" || "fs" in options) return session.unsupported(name);
        if ("fd" in options) {
          const file = options.fd;
          if (typeof file === "number" && descriptors.owns(file)) {
            args[1] = { ...options, fs: { read: fs.read, write: fs.write, writev: fs.writev, fsync: fs.fsync, close: fs.close } };
            return invoke();
          }
          const handle = file as FileHandle;
          const owner = fileHandles.get(handle);
          if (!owner || owner.session !== session || handle.fd < 0) return session.unsupported(name);
          args[1] = { ...options, fd: handle.fd, fs: handleFileSystem(session, handle) };
          const stream = invoke() as FileStream;
          owner.streams.add(stream);
          return stream;
        }
        args[1] = { ...options, fs: streamFileSystem(session) };
        return invoke();
      }
      const live = () => active.exit(invoke);
      if (key === "watch") return style === "promise" ? watchers.changes(args) : watchers.watch(args);
      if (key === "watchFile" || key === "unwatchFile") return watchers.poll(args, key === "unwatchFile");
      if (key === "mkdtempDisposableSync" || key === "mkdtempDisposable") {
        return directories.temporary(name, args, style === "sync");
      }
      if (key === "opendir" || key === "opendirSync") return directories.open(name, args, style);
      let filter;
      if (key === "cp" || key === "cpSync") {
        const options = args[2] as fs.CopyOptions | undefined;
        if (typeof options?.filter === "function") {
          filter = directories.copyFilter(args, style === "sync", AsyncLocalStorage.bind(options.filter));
        }
      }
      if (key === "glob" || key === "globSync") {
        const options = args[1] as fs.GlobOptions | undefined;
        const predicate = typeof options?.exclude === "function"
          ? AsyncLocalStorage.bind(options.exclude as (item: string | fs.Dirent) => boolean) : undefined;
        if (style === "promise") return directories.glob(args, Boolean(options?.withFileTypes), predicate);
        if (predicate) filter = directories.filter(args, predicate);
      }
      if (name === "fs.promises.open") return openFile(session, args, () => live() as Promise<FileHandle>, context.handles);
      if (owner === fs.promises && (key === "readFile" || key === "writeFile" || key === "appendFile")) {
        const file = args[0] as FileHandle;
        const owner = fileHandles.get(file);
        if (owner) {
          if (owner.session !== session) return session.unsupported(name);
          const params = args.slice(1);
          return session.call(name, [file.fd, ...fileParams(key, params)],
            () => active.exit(() => Reflect.apply(original, this, [owner.live, ...params])));
        }
      }
      if (owner === childProcess && !key.endsWith("Sync")) {
        return launchChild(session, context.channels, key, args,
          params => active.exit(() => Reflect.apply(original, this, params) as childProcess.ChildProcess));
      }
      if (owner === fs && descriptorOps.has(key.replace(/Sync$/, ""))) {
        return descriptors.call(session, key, args, params => active.exit(() => Reflect.apply(original, this, params)),
          key === "fstat" || key === "fstatSync" ? fileCodec("stat", args) : undefined);
      }
      if (!supported) return session.unsupported(name);
      if (name.startsWith("dns.")) {
        const input = owner === dns || owner === dns.promises ? args : [(this as dns.Resolver).getServers(), args];
        if (style === "promise") return session.call(name, input, live);
        const callback = args.pop();
        if (typeof callback !== "function") throw new TypeError("Expected DNS callback");
        const result = session.call(name, input, () => new Promise<unknown[]>((resolve, reject) => {
          const done = (error: unknown, ...values: unknown[]) => error ? reject(error) : resolve(values);
          active.exit(() => Reflect.apply(original, this, [...args, done]));
        }));
        session.callback(() => result.then(values => callback(null, ...values), error => callback(error)));
        return;
      }
      const op = key.replace(/Sync$/, "");
      const codec = fileCodec(op, args);
      const callback = style === "callback" ? args.pop() : undefined;
      const input = filter?.input ?? fileParams(op, args, 1);
      if (style === "sync") {
        try {
          return session.sync(name, input, live, digest, codec);
        } finally {
          filter?.stop();
        }
      }
      if (style === "promise") {
        const promise = session.call(name, input, live, codec);
        if (!filter) return promise;
        session.dispatchFirst();
        return promise.finally(filter.stop);
      }
      if (typeof callback !== "function") throw new TypeError("Expected file callback");
      const exists = key === "exists";
      const promise = session.call(name, input, () => new Promise((resolve, reject) => {
        args.push(exists ? resolve : (error: unknown, value: unknown) => error ? reject(error) : resolve(value));
        live();
      }), codec);
      if (filter) {
        if (key === "cp") session.dispatchFirst();
        promise.then(filter.stop, filter.stop);
      }
      session.callback(() => promise.then(value => {
        if (exists) return callback(value);
        if (value === undefined && op !== "stat" && op !== "cp") return callback(null);
        return callback(null, value);
      }, error => callback(error)));
    };
    if (owner === fs && descriptorOps.has(key)) {
      for (const symbol of Object.getOwnPropertySymbols(original)) {
        if (symbol.description === "customPromisifyArgs") Object.defineProperty(wrapped, symbol, { value: original[symbol] });
      }
    }
    if (owner === childProcess && (key === "execFile" || key === "exec")) supportPromisify(wrapped);
    if (owner === dns && (key === "lookup" || key === "lookupService")) {
      Object.defineProperty(wrapped, promisify.custom, { value: (...args: unknown[]) =>
        Reflect.apply(dns.promises[key], dns.promises, args) });
    }
    if (typeof original.native === "function") {
      Object.assign(wrapped, { native: original.native });
      install(wrapped, "native", style, name + ".native", supported);
    }
    Object.assign(owner, { [key]: wrapped });
    undo.push(() => Object.assign(owner, { [key]: original }));
  }

  try {
    if (shared) {
      for (const key of ["wait", "waitAsync"] as const) {
        const original = Reflect.get(Atomics, key);
        if (typeof original !== "function") continue;
        const wrapped = new Proxy(original, {
          apply(fn, receiver, args) {
            if (active.getStore() && shared.has(args[0]?.buffer)) return io.unsupported("Atomics." + key);
            return Reflect.apply(fn, receiver, args);
          },
        });
        Reflect.set(Atomics, key, wrapped);
        undo.push(() => { Reflect.set(Atomics, key, original); });
      }
    }
    const Worker = threads.Worker;
    threads.Worker = new Proxy(Worker, {
      construct(target, args, newTarget) {
        const context = active.getStore();
        if (!context) return Reflect.construct(target, args, newTarget);
        const [file, options] = args;
        return launchWorker(context.session, context.channels, newTarget.prototype, file, options,
          settings => active.exit(() => Reflect.construct(target, [file, settings])), shared);
      },
    });
    undo.push(() => { threads.Worker = Worker; });
    const fetch = globalThis.fetch;
    globalThis.fetch = (...args) => active.exit(() => fetch(...args));
    undo.push(() => { globalThis.fetch = fetch; });
    for (const [api, style, prefix] of [[dns, "callback", "dns."], [dns.promises, "promise", "dns.promises."]] as const) {
      install(api, "setServers", "sync", prefix + "setServers", false);
      for (const key of Object.keys(api)) {
        if (!/^(lookup|resolve|reverse)/.test(key)) continue;
        install(api, key, style, prefix + key, true);
        install(api.Resolver.prototype, key, style, prefix + "Resolver." + key, true);
      }
    }
    install(https, "createServer", "sync", "https.createServer", true);
    install(tls, "createServer", "sync", "tls.createServer", true);
    install(tls, "connect", "sync", "tls.connect", true);
    install(dgram, "createSocket", "sync", "dgram.createSocket", true);
    install(net.Server.prototype, "listen", "sync", "net.listen", true);
    install(net.Socket.prototype, "connect", "sync", "net.connect", true);
    for (const key of Object.keys(fs)) {
      if (!/^[a-z]/.test(key) || key === "promises") continue;
      const op = key.replace(/Sync$/, "");
      install(fs, key, key.endsWith("Sync") ? "sync" : "callback", "fs." + key, files.has(op));
    }
    for (const key of Object.keys(fs.promises)) {
      install(fs.promises, key, "promise", "fs.promises." + key, files.has(key));
    }
    for (const key of ["spawnSync", "execFileSync", "execSync", "spawn", "execFile", "exec", "fork"]) {
      install(childProcess, key, "sync", "child_process." + key, key.endsWith("Sync"));
    }
    syncBuiltinESMExports();
    const drive = () => driver({
      call: (name, input, live, codec) => io.call(name, input, () => active.exit(live), codec),
    });
    if (options.settleTimeoutMs !== undefined) {
      const owned = () => active.getStore()?.session === io;
      undo.push(trackDriverTimers(owned, io));
      undo.push(trackDriverSignals(owned, io));
    }
    const context = { session: io, handles, channels };
    const value = await channels.run(() => io.run(() => active.run(context, drive), onCallbackFailure));
    if (watchers.size) return io.unsupported("unclosed watch iterator");
    if (directories.size) return io.unsupported("unclosed directory");
    if (descriptors.size) return io.unsupported("unclosed file descriptor");
    if (handles.size) await Promise.all(handles.values());
    if (handles.size) return io.unsupported("unclosed FileHandle");
    return value;
  } finally {
    for (const restore of undo.reverse()) restore();
    syncBuiltinESMExports();
    hooks.deregister();
    await watchers.dispose();
    descriptors.dispose();
    await directories.dispose();
    await Promise.allSettled([...handles.keys()].map(cleanup => cleanup()));
  }
}

export type NodeIOTape = { version: 2; calls: IOTape["calls"] };

export function recordNodeIO<T>(driver: Driver<T>, options: NodeIOOptions = {}): Promise<{ value: T; tape: NodeIOTape }> {
  return recordNodeSession(driver, options);
}

export async function recordNodeSession<T>(driver: Driver<T>, options: NodeIOOptions,
  onCallbackFailure?: CallbackFailureMapper<T>): Promise<{ value: T; tape: NodeIOTape }> {
  const { value, tape } = await recordSession(io => withNodeIO(io, driver, options, onCallbackFailure),
    options, () => setImmediate(), action => active.exit(action));
  return { value, tape: { version: 2, calls: tape.calls } };
}

export async function replayNodeIO<T>(tape: unknown, driver: Driver<T>, options: NodeIOOptions = {}): Promise<T> {
  if (!tape || typeof tape !== "object" || !("version" in tape) || tape.version !== 2 || !("calls" in tape)) {
    throw new IOReplayError("invalid", "Expected a Node I/O recording");
  }
  return replaySession({ version: 1, calls: tape.calls }, io => withNodeIO(io, driver, options), options, () => setImmediate());
}
