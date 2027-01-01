import fs from "node:fs";
import { basename, delimiter, resolve } from "node:path";
import { createRequire, registerHooks, syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
import { getCallSites } from "node:util";
import { isMainThread } from "node:worker_threads";

/**
 * One observation. `path` is a file or directory that a call named, `list` a directory whose entries it read,
 * `tree` a directory read at any depth, `module` a file that an import loaded, `want` an import specifier, and
 * `opaque` work that no hook can follow. `env` is a variable, or all that start with the part before a `*`.
 * A parent names each Node process and worker with `child` and then `ended`, and one that loaded this file adds `follows`.
 * Vitest's own process ends with `end`, after it names its module graph.
 */
export type ReadEvent = ["start", "main" | "test"] | ["end", ""]
  | ["path" | "list" | "tree" | "module" | "want" | "opaque" | "env" | "child" | "follows" | "ended", string];

// Loads before the code under test, which can replace any of these functions.
const { readFileSync, writeSync } = fs;
const log = fs.openSync(process.env.TENKEI_READS!, "a");
const seen = new Set<string>();
// This process runs Vitest itself. Its own workers and native compilers are known, so they stay traceable.
const host = isMainThread && /[\\/]gap-vitest\.[jt]s$/.test(process.argv[1] ?? "");
const require = createRequire(import.meta.url);

let listing = true;
/** Run the search for the one test file whose name is already known. What else it finds does not matter. */
export async function unlisted<T>(search: () => Promise<T>) {
  listing = false;
  try {
    return await search();
  } finally {
    listing = true;
  }
}

export function record(...event: ReadEvent) {
  if (!listing && event[0] === "list") return;
  const line = JSON.stringify(event) + "\n";
  if (seen.has(line)) return;
  seen.add(line);
  writeSync(log, line);
}
record("start", host ? "main" : "test");

function pathOf(value: unknown) {
  if (typeof value === "string") return resolve(value);
  if (value instanceof Uint8Array) return resolve(Buffer.from(value).toString());
  if (value instanceof URL && value.protocol === "file:") return fileURLToPath(value);
}

/** Call `before` with the arguments of every call. A proxy keeps the name, length and attached properties. */
function observe(owner: object, name: string, before: (args: unknown[]) => void) {
  const original = Reflect.get(owner, name);
  if (typeof original !== "function") return;
  const value: unknown = new Proxy(original, {
    apply(target, self, args) {
      before(args);
      return Reflect.apply(target, self, args);
    },
    construct(target, args, type): object {
      before(args);
      return Reflect.construct(target, args, type === value ? target : type);
    },
  });
  const property = Object.getOwnPropertyDescriptor(owner, name);
  if (!property || property.configurable) {
    Object.defineProperty(owner, name, { value, writable: true, enumerable: property?.enumerable ?? true, configurable: true });
  } else if (property.writable) Reflect.set(owner, name, value);
  else record("opaque", "cannot observe " + name);
}

/** Whether a .env file names other variables. Vite expands them from a copy of the environment. */
function expands(path: string) {
  try {
    return readFileSync(path, "utf8").includes("$");
  } catch {
    return false;
  }
}

const plain = new Set(["Stats", "Dirent", "Dir", "constants", "promises", "_toUnixTimestamp"]);
function observeFiles(api: object) {
  for (const name of Object.keys(api)) {
    if (plain.has(name)) continue;
    observe(api, name, args => {
      if (/^glob/.test(name)) {
        const options = args[1] as { cwd?: string | URL } | undefined;
        const patterns = [args[0]].flat().map(String);
        // A pattern can leave its directory, and then nothing bounds what it lists.
        if (patterns.some(pattern => /(^|[\\/,{])(\.\.|[\\/]|[A-Za-z]:)/.test(pattern))) record("opaque", "glob outside its directory");
        return record("tree", pathOf(options && typeof options === "object" && options.cwd || ".")!);
      }
      const first = pathOf(args[0]);
      if (first === undefined) return;
      if (/^\.env(\.|$)/.test(basename(first)) && expands(first)) record("env", "*");
      const options = args.find(arg => arg && typeof arg === "object" && "recursive" in arg) as { recursive?: unknown } | undefined;
      if (/^cp/.test(name)) record("opaque", "copies a tree");
      const lists = /^(readdir|opendir|watch)/.test(name);
      record(lists ? options?.recursive ? "tree" : "list" : "path", first);
      if (!/^(rename|copyFile|link|symlink)/.test(name)) return;
      const second = pathOf(args[1]);
      if (second !== undefined) record("path", second);
    });
  }
}
observeFiles(fs);
observeFiles(fs.promises);

const opaque = (owner: object, names: string[], allowed: (args: unknown[]) => boolean = () => false) => {
  for (const name of names) observe(owner, name, args => {
    if (!allowed(args)) record("opaque", name);
  });
};
const inside = (path: unknown, packages: RegExp) => {
  const text = path instanceof URL ? path.href : String(path);
  return host && packages.test(text.replaceAll("\\", "/"));
};
const vitest = /\/node_modules\/(vitest|tinypool)\//;
// gap-children.ts follows what a test starts.
if (host) {
  opaque(require("node:child_process"), ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync"],
    args => inside(args[0], /\/(@esbuild\/[^/]+|esbuild)\/bin\/esbuild(\.exe)?$/));
  opaque(require("node:child_process"), ["fork"], args => inside(args[0], vitest));
  opaque(require("node:worker_threads"), ["Worker"], args => inside(args[0], vitest));
  opaque(require("node:cluster"), ["fork"]);
}
opaque(require("node:module"), ["register"]);
opaque(require("node:test"), ["run"]);
// The runner captured these functions when it loaded, so a custom snapshot path is invisible.
opaque(require("node:test").snapshot, ["setResolveSnapshotPath"]);
opaque(process, ["binding", "_linkedBinding", "execve"]);
// Compilers that Vitest loads. They read only what the module graph and the configuration name.
opaque(process, ["dlopen"], args => inside(args[1], /\/node_modules\/(@rollup|@rolldown|rolldown|@oxc-[^/]+|oxc-[^/]+|lightningcss[^/]*|fsevents|@esbuild)\//));
observe(process, "loadEnvFile", args => record("path", pathOf(args[0] ?? ".env")!));
// These read a variable in native code.
for (const name of ["homedir", "userInfo"]) observe(require("node:os"), name, () => ["HOME", "USERPROFILE"].forEach(name => record("env", name)));
syncBuiltinESMExports();

// Node copies the environment for a process or worker, and Vite and Vitest for the code that they run, which
// shows its own reads. Of the copies that Vite makes, a test can see the names that start with its prefixes.
const copies = /^node:(internal\/)?(child_process|worker)|\/node_modules\/(vite|vitest|@vitest|tinypool|std-env)\//;
let listed: string[] = [];
let copied: string | undefined;
process.env = new Proxy(process.env, {
  get(env, name) {
    // Reading every value right after its name is part of the copy.
    if (typeof name === "string" && name !== copied) record("env", name);
    copied = undefined;
    return Reflect.get(env, name);
  },
  has(env, name) {
    if (typeof name === "string") record("env", name);
    return Reflect.has(env, name);
  },
  getOwnPropertyDescriptor(env, name) {
    if (typeof name === "string") {
      if (listed[0] === name) {
        listed.shift();
        copied = name;
      } else record("env", name);
    }
    return Reflect.getOwnPropertyDescriptor(env, name);
  },
  ownKeys(env) {
    const keys = Reflect.ownKeys(env);
    const caller = getCallSites(2)[1]?.scriptName.replaceAll("\\", "/") ?? "";
    if (copies.test(caller)) ["VITE_*", "VITEST_*"].forEach(name => record("env", name));
    // These loggers look for their own options, in either case.
    else if (/\/node_modules\/(obug|debug)\//.test(caller)) ["DEBUG_*", "debug_*"].forEach(name => record("env", name));
    else if (!/\/npm\/law-config\.[jt]s$/.test(caller)) record("env", "*");
    listed = keys.filter(key => typeof key === "string");
    return keys;
  },
  // The environment turns a value into a string itself.
  set(env, name, value) {
    return Reflect.set(env, name, value);
  },
});

// These open files outside node:fs.
const native = new Set(["node:sqlite", "node:wasi", "node:http2"]);
// A plugin that calls a bundler itself can make it read files that the module graph never names.
const bundler = /^(esbuild|rolldown|rollup)($|\/)/;
const toolchain = /\/node_modules\/(vite|vitest|@vitest|esbuild|rolldown|rollup|@rolldown|@rollup)\//;
registerHooks({
  resolve(specifier, context, next) {
    record("want", specifier);
    if (bundler.test(specifier) && !toolchain.test(context.parentURL ?? "")) record("opaque", specifier);
    const result = next(specifier, context);
    if (result.url.startsWith("file:")) record("module", fileURLToPath(result.url));
    else if (!host && native.has(result.url)) record("opaque", result.url);
    return result;
  },
  // A later hook can resolve a specifier without calling the one above.
  load(url, context, next) {
    if (url.startsWith("file:")) record("module", fileURLToPath(url));
    return next(url, context);
  },
});
// NODE_PATH adds places that hold packages. A preload from NODE_OPTIONS runs before this file.
for (const dir of process.env.NODE_PATH?.split(delimiter).filter(Boolean) ?? []) record("list", resolve(dir));
const quiet = /^--(max-old-space-size=\d+|no-warnings|no-deprecation|trace-warnings|trace-deprecation|disable-warning=\S+|use-(openssl|bundled|system)-ca)$/;
for (const option of process.env.NODE_OPTIONS?.split(/\s+/).filter(Boolean) ?? []) {
  if (!quiet.test(option)) record("opaque", "NODE_OPTIONS");
}
