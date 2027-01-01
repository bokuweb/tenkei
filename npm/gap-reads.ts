import fs from "node:fs";
import { delimiter, resolve } from "node:path";
import { createRequire, registerHooks, syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
import { isMainThread } from "node:worker_threads";

/**
 * One observation. `path` is a file or directory that a call named, `list` a directory whose entries it read,
 * `tree` a directory read at any depth, `module` a file that an import loaded, `want` an import specifier, and
 * `opaque` work that no hook can follow. Vitest's own process ends with `end`, after it names its module graph.
 */
export type ReadEvent = ["start", "main" | "test"] | ["end", ""] | ["path" | "list" | "tree" | "module" | "want" | "opaque", string];

// Loads before the code under test, which can replace any of these functions.
const { writeSync } = fs;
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
opaque(require("node:child_process"), ["spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync"],
  args => inside(args[0], /\/(@esbuild\/[^/]+|esbuild)\/bin\/esbuild(\.exe)?$/));
opaque(require("node:child_process"), ["fork"], args => inside(args[0], vitest));
opaque(require("node:worker_threads"), ["Worker"], args => inside(args[0], vitest));
opaque(require("node:cluster"), ["fork"]);
opaque(require("node:module"), ["register"]);
opaque(require("node:test"), ["run"]);
// The runner captured these functions when it loaded, so a custom snapshot path is invisible.
opaque(require("node:test").snapshot, ["setResolveSnapshotPath"]);
opaque(process, ["binding", "_linkedBinding", "execve"]);
// Compilers that Vitest loads. They read only what the module graph and the configuration name.
opaque(process, ["dlopen"], args => inside(args[1], /\/node_modules\/(@rollup|@rolldown|rolldown|@oxc-[^/]+|oxc-[^/]+|lightningcss[^/]*|fsevents|@esbuild)\//));
observe(process, "loadEnvFile", args => record("path", pathOf(args[0] ?? ".env")!));
syncBuiltinESMExports();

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
