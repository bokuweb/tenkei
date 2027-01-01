import type { ChildProcess, ProcessEnvOptions } from "node:child_process";
import { randomUUID } from "node:crypto";
import { realpathSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { basename, isAbsolute } from "node:path";
import { SHARE_ENV, type Worker, type WorkerOptions } from "node:worker_threads";
import type { ReadEvent } from "./gap-reads.ts";

/** What a test starts has to load the mutant and write the same logs. These variables say which. */
const own = ["TENKEI_PATCH", "TENKEI_REACH", "TENKEI_READS"];
const childVariable = "TENKEI_CHILD";
const require = createRequire(import.meta.url);

type Spawn = { file: string; args?: string[]; envPairs?: string[] };
type Record = (...event: ReadEvent) => void;

/** The option that loads `preload`, as Node splits NODE_OPTIONS. */
const optionFor = (preload: string) => "--require " + JSON.stringify(preload);

/** A Node process reads files through functions that its preload can follow. Anything else is unknown. */
function isNode(file: string) {
  if (/^node(\.exe)?$/.test(file) || file === process.execPath) return true;
  try {
    return isAbsolute(file) && realpathSync(file) === realpathSync(process.execPath);
  } catch {
    return false;
  }
}

/** Load `preload` in every Node process and worker that this one starts. `env` is the environment without an observer. */
export function followChildren(preload: string, env: NodeJS.ProcessEnv, record?: Record) {
  const settings = Object.fromEntries(own.flatMap(name => env[name] ? [[name, env[name]]] : []));
  const option = optionFor(preload);

  // Only the parent knows that a child started, and only the child knows that it could follow its reads.
  const started = (child?: string) => record?.("child", child!);
  const ended = (child?: string) => record?.("ended", child!);

  /** The variables that a child needs beyond its own, or undefined if the preload cannot work there. */
  function additions(file: string, args: readonly string[], options = "") {
    // The permission model would deny the logs.
    if ([...args, options].some(text => /--(experimental-)?permission\b/.test(text))) {
      record?.("opaque", "permission model");
      return;
    }
    const child = isNode(file) ? randomUUID() : undefined;
    if (child) started(child);
    else record?.("opaque", "child process " + basename(file));
    // The command of a PATH decides which program runs.
    if (child && !isAbsolute(file)) record?.("env", "PATH");
    // A shell can start Node too, so it also gets the preload.
    return { child, variables: { ...settings, ...(child && { [childVariable]: child }), NODE_OPTIONS: [options, option].filter(Boolean).join(" ") } };
  }

  const processes: typeof import("node:child_process") = require("node:child_process");
  const prototype = processes.ChildProcess.prototype as unknown as { spawn(this: ChildProcess, options: Spawn): unknown };
  const spawn = prototype.spawn;
  // Every asynchronous function of the module ends here, also through util.promisify.
  prototype.spawn = function (options) {
    const pairs = options.envPairs ?? [];
    const added = additions(options.file, options.args ?? [], pairs.find(pair => pair.startsWith("NODE_OPTIONS="))?.slice("NODE_OPTIONS=".length));
    if (!added) return Reflect.apply(spawn, this, [options]);
    const { child, variables } = added;
    const envPairs = [...pairs.filter(pair => !(pair.split("=", 1)[0] in variables)), ...Object.entries(variables).map(([name, value]) => `${name}=${value}`)];
    if (child) this.once("exit", () => ended(child));
    return Reflect.apply(spawn, this, [{ ...options, envPairs }]);
  };

  /** Call a synchronous function with the changed environment in its options, which follow the optional arguments. */
  function follow(name: "spawnSync" | "execFileSync" | "execSync") {
    const original: Function = processes[name];
    Reflect.set(processes, name, new Proxy(original, {
      apply(target, self, args: unknown[]) {
        const [file, second] = args;
        const at = name === "execSync" || !Array.isArray(second) && second != null ? 1 : 2;
        const options = (args[at] ?? {}) as ProcessEnvOptions & { shell?: unknown };
        if (typeof file !== "string" || typeof options !== "object") return Reflect.apply(target, self, args);
        const given = options.env ?? env;
        const shell = name === "execSync" || options.shell;
        const added = additions(shell ? "sh" : file, Array.isArray(second) ? second.map(String) : [], given.NODE_OPTIONS);
        if (!added) return Reflect.apply(target, self, args);
        const call = [...args];
        call[at] = { ...options, env: { ...given, ...added.variables } };
        try {
          return Reflect.apply(target, self, call);
        } finally {
          if (added.child) ended(added.child);
        }
      },
    }));
  }
  for (const name of ["spawnSync", "execFileSync", "execSync"] as const) follow(name);

  const threads: typeof import("node:worker_threads") = require("node:worker_threads");
  const original = threads.Worker;
  const followed: typeof Worker = new Proxy(original, {
    construct(target, [file, options = {}]: [string | URL, WorkerOptions?], type) {
      const create = (options: WorkerOptions): Worker => Reflect.construct(target, [file, options], type === followed ? target : type);
      if (options === null || typeof options !== "object" || options.env === SHARE_ENV) {
        record?.("opaque", "worker with a shared environment");
        return create(options);
      }
      const child = randomUUID();
      const variables = { ...options.env ?? env, ...settings, [childVariable]: child };
      let worker: Worker;
      try {
        worker = create({ ...options, env: variables, execArgv: [...options.execArgv ?? process.execArgv, "--require", preload] });
      } catch (error) {
        // Some options of this process are invalid for a worker when they are named.
        if ((error as NodeJS.ErrnoException).code !== "ERR_WORKER_INVALID_EXEC_ARGV" || options.execArgv) throw error;
        worker = create({ ...options, env: variables });
      }
      started(child);
      worker.once("exit", () => ended(child));
      return worker;
    },
  });
  Reflect.set(threads, "Worker", followed);
  syncBuiltinESMExports();

  const child = env[childVariable];
  delete env[childVariable];
  if (child) record?.("follows", child);
}

/** Leave the options that the parent chose, for the code of this process. */
export function removeOption(preload: string, env: NodeJS.ProcessEnv) {
  const options = env.NODE_OPTIONS?.replace(optionFor(preload), "").trim();
  if (options) env.NODE_OPTIONS = options;
  else delete env.NODE_OPTIONS;
}
