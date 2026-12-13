import fs from "node:fs";
import { digest } from "./node-descriptor.ts";
import type { IOCodec, Session } from "./io-session.ts";

type Entry = fs.Dirent | null;
type Callback<T> = (...args: [NodeJS.ErrnoException] | [null, T]) => void;
type Outside = <T>(action: () => T) => T;

function deliver<T>(io: Session, task: Promise<T>, callback?: Callback<T>) {
  if (!callback) return task;
  io.callback(() => task.then(value => callback(null, value), error => callback(error)));
}

export class Directories {
  private next = 0;
  private handles = new Set<() => Promise<void>>();
  private io: Session;
  private outside: Outside;
  private codec: IOCodec<Entry>;

  constructor(io: Session, outside: Outside, codec: IOCodec<Entry>) {
    this.io = io;
    this.outside = outside;
    this.codec = codec;
  }

  get size() { return this.handles.size; }

  async dispose() {
    await Promise.allSettled([...this.handles].map(close => close()));
  }

  open(name: string, args: unknown[], style: "sync" | "callback" | "promise") {
    const id = this.next++;
    let live: fs.Dir | undefined;
    const callback = style === "callback" ? args.pop() : undefined;
    if (style === "callback" && typeof callback !== "function") throw new TypeError("Expected directory callback");
    const attach = (path: string) => this.directory(id, path, live);
    if (style === "sync") {
      const path = this.io.sync(name, args, () => this.outside(() => {
        live = Reflect.apply(fs.opendirSync, fs, args);
        return live!.path;
      }), digest);
      return attach(path);
    }
    const opened = this.io.call(name, args, () => this.outside(async () => {
      live = await Reflect.apply(fs.promises.opendir, fs.promises, args);
      return live!.path;
    }));
    return deliver(this.io, opened.then(attach), callback as Callback<fs.Dir> | undefined);
  }

  private directory(id: number, path: string, live?: fs.Dir): fs.Dir {
    const { io, outside, codec, handles } = this;
    const cleanup = async () => { await live?.close(); };
    handles.add(cleanup);
    function readSync() {
      return io.sync("dir.readSync", id, () => outside(() => live!.readSync()), digest, codec);
    }
    function read(callback?: Callback<Entry>) {
      if (callback && !handles.has(cleanup)) return readSync();
      return deliver(io, io.call("dir.read", id, () => outside(() => live!.read()), codec), callback);
    }
    function closeSync() {
      io.sync("dir.closeSync", id, () => outside(() => live!.closeSync()), digest);
      handles.delete(cleanup);
    }
    function close(callback?: (error: NodeJS.ErrnoException | null) => void) {
      const task = io.call("dir.close", id, () => outside(() => live!.close())).then(() => {
        handles.delete(cleanup);
      });
      if (!callback) return task;
      io.callback(() => task.then(() => callback(null), callback));
    }
    async function* entries() {
      try {
        for (;;) {
          const entry = await read();
          if (!entry) return;
          yield entry;
        }
      } finally {
        await close();
      }
    }
    return Object.setPrototypeOf({
      get path() { return path; },
      readSync, read, closeSync, close, entries,
      [Symbol.asyncIterator]: entries,
      [Symbol.dispose]() { if (handles.has(cleanup)) closeSync(); },
      async [Symbol.asyncDispose]() { if (handles.has(cleanup)) await close(); },
    }, fs.Dir.prototype);
  }

  temporary(name: string, args: unknown[], sync: boolean) {
    const { io, outside } = this;
    const id = this.next++;
    if (sync) {
      let live: fs.DisposableTempDir;
      const path = io.sync(name, args, () => outside(() => {
        live = Reflect.apply(fs.mkdtempDisposableSync, fs, args);
        return live.path;
      }), digest);
      function remove(action: "remove" | typeof Symbol.dispose) {
        const run = () => outside(() => live?.[action]());
        if (io.failed) return run();
        return io.sync(action === "remove" ? "temp.removeSync" : "temp.dispose", id, run, digest);
      }
      return { path, remove: () => remove("remove"), [Symbol.dispose]: () => remove(Symbol.dispose) };
    }
    let live: fs.promises.DisposableTempDir;
    async function remove(action: "remove" | typeof Symbol.asyncDispose) {
      const run = () => outside(() => live?.[action]());
      if (io.failed) return run();
      return io.call(action === "remove" ? "temp.remove" : "temp.asyncDispose", id, run);
    }
    return io.call(name, args, () => outside(async () => {
      live = await Reflect.apply(fs.promises.mkdtempDisposable, fs.promises, args);
      return live.path;
    })).then(path => ({
      __proto__: null,
      path,
      remove: () => remove("remove"),
      [Symbol.asyncDispose]: () => remove(Symbol.asyncDispose),
    }));
  }

  copyFilter(args: unknown[], sync: boolean,
    predicate: (source: string, destination: string) => boolean | Promise<boolean>) {
    const { io } = this;
    const id = this.next++;
    const options = args[2] as fs.CopyOptions;
    const input = [args[0], args[1], { ...options, filter: { predicate: id } }];
    type Pair = [string, string];
    let next = 0;
    function decide(paths: Pair, replay: boolean) {
      const index = next++;
      function accept(value: boolean) {
        if (typeof value !== "boolean") return io.unsupported("non-boolean copy filter result");
        io.sync("cp.decision", [id, index, value], () => {}, digest);
        return value;
      }
      function reject(error: unknown) {
        io.sync("cp.throw", [id, index, error], () => {}, digest);
        if (!replay) throw error;
        return false;
      }
      let result;
      try {
        result = predicate(...paths);
      } catch (error) {
        return reject(error);
      }
      if (typeof result === "boolean") return accept(result);
      if (sync) {
        void Promise.resolve(result).catch(() => {});
        return io.unsupported("async copy filter in cpSync");
      }
      return Promise.resolve(result).then(accept, reject);
    }
    function filter(...paths: Pair) {
      return decide(io.sync("cp.candidate", input, () => paths, digest), false);
    }
    args[2] = { ...options, filter };
    const stop = io.onSync<Pair>("cp.candidate", input, digest, paths => decide(paths, true));
    return { input, stop };
  }

  filter(args: unknown[], predicate: (item: string | fs.Dirent) => boolean) {
    const { io, codec } = this;
    const id = this.next++;
    const options = args[1] as fs.GlobOptions;
    const input = [args[0], { ...options, exclude: { predicate: id } }];
    const candidateCodec: IOCodec<string | fs.Dirent> = {
      encode: value => typeof value === "string" ? value : codec.encode(value),
      decode: data => typeof data === "string" ? data : codec.decode(data)!,
    };
    function decide(candidate: string | fs.Dirent, replay: boolean) {
      let decision;
      try {
        decision = predicate(candidate);
      } catch (error) {
        io.sync("glob.throw", [id, error], () => {}, digest);
        if (!replay) throw error;
        return false;
      }
      if (typeof decision !== "boolean") {
        void Promise.resolve(decision).catch(() => {});
        return io.unsupported("non-boolean glob exclude result");
      }
      io.sync("glob.decision", [id, decision], () => {}, digest);
      return decision;
    }
    function exclude(item: string | fs.Dirent) {
      return decide(io.sync("glob.candidate", id, () => item, digest, candidateCodec), false);
    }
    args[1] = { ...options, exclude };
    const stop = io.onSync("glob.candidate", id, digest, item => decide(item, true), candidateCodec);
    return { input, stop };
  }

  async *glob(args: unknown[], withTypes: boolean, predicate?: (item: string | fs.Dirent) => boolean) {
    const filter = predicate && this.filter(args, predicate);
    const id = this.next++;
    let live: AsyncIterator<string | fs.Dirent> | undefined;
    let done = false;
    try {
      for (;;) {
        const value = await this.io.call("fs.promises.glob.next", [id, filter?.input ?? args], () => this.outside(async () => {
          live ??= Reflect.apply(fs.promises.glob, fs.promises, args);
          const item = await live!.next();
          return item.done ? null : item.value;
        }), withTypes ? this.codec : undefined);
        if (value === null) {
          done = true;
          return;
        }
        yield value;
      }
    } finally {
      filter?.stop();
      if (!done) {
        await this.io.call("fs.promises.glob.return", id, () => this.outside(async () => {
          await live?.return?.();
        }));
      }
    }
  }
}
