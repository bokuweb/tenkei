import { createHash } from "node:crypto";
import fs from "node:fs";
import { registerHooks, syncBuiltinESMExports } from "node:module";
import { dirname, isAbsolute, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { types } from "node:util";
import workers from "node:worker_threads";

import { nodeInputTrackingEnabled } from "./node-input-scope.ts";

const journalVariable = "TENKEI_ORACLE_NODE_INPUTS_FILE";
const workerContext = "tenkei.node-inputs.journal";
const inherited = workers.isMainThread ? undefined : workers.getEnvironmentData(workerContext);
const journal = typeof inherited === "string" ? inherited : process.env[journalVariable];
if (typeof journal === "string" && isAbsolute(journal)) installInputCapture(journal);

type Entry =
  | { kind: "begin" | "end" | "incomplete" }
  | { kind: "read"; path: string; digest: string }
  | { kind: "write"; path: string };

type Input = { path: string; digest: string };
type Operation = (...args: unknown[]) => unknown;

function installInputCapture(journal: string): void {
  const { closeSync, fstatSync, lstatSync, openSync, readSync, statSync, writeSync } = fs;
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

  function ownedByRunner(path: string): boolean {
    const real = tryRealpath(path);
    const candidate = real ?? tryRealpath(dirname(path));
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

  function watchedPath(target: unknown): string | undefined {
    if (lost || !nodeInputTrackingEnabled()) return undefined;
    try {
      const path = requestedPath(target);
      if (path === undefined) markIncomplete();
      else if (!ownedByRunner(path)) return path;
    } catch {
      markIncomplete();
    }
    return undefined;
  }

  function digest(path: string): string | undefined {
    let input: number | undefined;
    try {
      if (!statSync(path).isFile()) return undefined;
      input = openSync(path, O_RDONLY | O_NONBLOCK | O_NOCTTY);
      const metadata = fstatSync(input);
      if (!metadata.isFile() || !Number.isSafeInteger(metadata.size)) return undefined;
      const hash = createHash("sha256");
      const chunk = Buffer.allocUnsafe(64 * 1024);
      let remaining = metadata.size;
      while (remaining > 0) {
        const count = readSync(input, chunk, 0, Math.min(chunk.length, remaining), null);
        if (count === 0) return undefined;
        hash.update(chunk.subarray(0, count));
        remaining -= count;
      }
      return readSync(input, chunk, 0, 1, null) === 0 ? hash.digest("hex") : undefined;
    } catch (error) {
      const code = (error as NodeJS.ErrnoException)?.code;
      return code === "ENOENT" || code === "ENOTDIR" ? "missing" : undefined;
    } finally {
      if (input !== undefined) {
        try { closeSync(input); } catch { markIncomplete(); }
      }
    }
  }

  function observe(path: string): Input | undefined {
    const observed = digest(path);
    if (observed === undefined) markIncomplete();
    else {
      record({ kind: "read", path, digest: observed });
      return { path, digest: observed };
    }
    return undefined;
  }

  function verify(input: Input | undefined): void {
    if (input === undefined) return;
    const after = digest(input.path);
    if (after === undefined) markIncomplete();
    else if (after !== input.digest) {
      record({ kind: "read", path: input.path, digest: after });
    }
  }

  function completedWrite(path: string): void {
    record({ kind: "write", path });
    const real = tryRealpath(path);
    if (real !== undefined && real !== path) record({ kind: "write", path: real });
  }

  function read(target: unknown): Input | undefined {
    const path = watchedPath(target);
    return path === undefined ? undefined : observe(path);
  }

  function startWrite(target: unknown, options: unknown, append: boolean): string | undefined {
    const path = watchedPath(target);
    if (path === undefined) return undefined;
    try {
      let flag: PropertyDescriptor | undefined;
      for (let owner = options; typeof owner === "object" && owner !== null; owner = Object.getPrototypeOf(owner)) {
        if (types.isProxy(owner)) {
          markIncomplete();
          return path;
        }
        flag = Object.getOwnPropertyDescriptor(owner, "flag");
        if (flag) break;
      }
      if (flag && !("value" in flag)) markIncomplete();
      else if (append || flagKeepsContents(flag?.value)) observe(path);
    } catch {
      markIncomplete();
    }
    return path;
  }

  function flagKeepsContents(flag: unknown): boolean {
    if (typeof flag === "number") return (flag & fs.constants.O_TRUNC) === 0;
    return typeof flag === "string" && /^[ar]/.test(flag);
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

  const readCapture = (args: unknown[]) => {
    const input = read(args[0]);
    return () => verify(input);
  };
  const writeCapture = (append: boolean) => (args: unknown[]) => {
    const path = startWrite(args[0], args[2], append);
    return (ok: boolean) => {
      if (ok && path !== undefined) completedWrite(path);
    };
  };

  const wrap = <T>(operation: T, wrapping: (fn: Operation) => Operation): T =>
    wrapping(operation as Operation) as T;
  fs.readFileSync = wrap(fs.readFileSync, (fn) => wrapSync(fn, readCapture));
  fs.readFile = wrap(fs.readFile, (fn) => wrapCallback(fn, readCapture));
  fs.promises.readFile = wrap(fs.promises.readFile, (fn) => wrapPromise(fn, readCapture));
  fs.writeFileSync = wrap(fs.writeFileSync, (fn) => wrapSync(fn, writeCapture(false)));
  fs.writeFile = wrap(fs.writeFile, (fn) => wrapCallback(fn, writeCapture(false)));
  fs.promises.writeFile = wrap(fs.promises.writeFile, (fn) => wrapPromise(fn, writeCapture(false)));
  fs.appendFileSync = wrap(fs.appendFileSync, (fn) => wrapSync(fn, writeCapture(true)));
  fs.appendFile = wrap(fs.appendFile, (fn) => wrapCallback(fn, writeCapture(true)));
  fs.promises.appendFile = wrap(fs.promises.appendFile, (fn) => wrapPromise(fn, writeCapture(true)));

  registerHooks({
    load(url, context, nextLoad) {
      const input = url.startsWith("file:") ? read(new URL(url)) : undefined;
      try { return nextLoad(url, context); } finally { verify(input); }
    },
  });

  installWorkerPropagation(journal);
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
