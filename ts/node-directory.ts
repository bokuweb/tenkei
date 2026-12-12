import fs from "node:fs";
import { digest } from "./node-descriptor.ts";
import type { IOCodec, Session } from "./io-session.ts";

type Entry = fs.Dirent | null;
type Callback<T> = (...args: [NodeJS.ErrnoException] | [null, T]) => void;
type Outside = <T>(action: () => T) => T;

function deliver<T>(task: Promise<T>, callback?: Callback<T>) {
  if (!callback) return task;
  task.then(value => callback(null, value), error => callback(error));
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
    return deliver(opened.then(attach), callback as Callback<fs.Dir> | undefined);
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
      return deliver(io.call("dir.read", id, () => outside(() => live!.read()), codec), callback);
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
      task.then(() => callback(null), callback);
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

  async *glob(args: unknown[], withTypes: boolean) {
    const id = this.next++;
    let live: AsyncIterator<string | fs.Dirent> | undefined;
    let done = false;
    try {
      for (;;) {
        const value = await this.io.call("fs.promises.glob.next", [id, args], () => this.outside(async () => {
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
      if (!done) {
        await this.io.call("fs.promises.glob.return", id, () => this.outside(async () => {
          await live?.return?.();
        }));
      }
    }
  }
}
