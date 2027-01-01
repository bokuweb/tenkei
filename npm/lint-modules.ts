/**
 * Finds the modules of a project that lint reads beyond the file it checks: a relative
 * import, a `#` import, or a package of the same workspace. It names no file of an
 * installed package, and no production source, which holds no test. The rules follow
 * `modules.js` of `@tanstack/eslint-plugin-oracles` (MIT, Kyle Mathews).
 */
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";

type Manifest = { private?: unknown; main?: string; exports?: unknown; imports?: unknown };

export function projectModules() {
  const manifests = new Map<string, Manifest | undefined>();

  /** The package.json in a directory. One that does not parse is empty. */
  function manifest(directory: string) {
    if (!manifests.has(directory)) {
      const file = join(directory, "package.json");
      let parsed: Manifest | undefined;
      if (existsSync(file)) {
        try {
          parsed = JSON.parse(readFileSync(file, "utf8")) ?? {};
        } catch {
          parsed = {};
        }
      }
      manifests.set(directory, parsed);
    }
    return manifests.get(directory);
  }

  function owner(directory: string) {
    for (const at of ancestors(directory)) if (manifest(at)) return at;
  }

  /** What the nearest package.json gives for a `#` import: a path, or a package. */
  function subpathImport(directory: string, specifier: string) {
    const found = owner(directory);
    const imports = found && manifest(found)!.imports;
    const target = isObject(imports) ? mapped(imports, specifier) : undefined;
    return target === undefined ? undefined : { owner: found!, target };
  }

  /** The module of a package that a workspace links into node_modules. */
  function workspaceModule(directory: string, specifier: string) {
    const parts = specifier.split("/");
    const length = specifier.startsWith("@") ? 2 : 1;
    const name = parts.slice(0, length).join("/");
    const subpath = [".", ...parts.slice(length)].join("/");
    const linked = ancestors(directory).map(at => join(at, "node_modules", name)).find(existsSync);
    if (linked === undefined) return;
    const real = realPath(linked);
    if (isInstalled(real, directory)) return;
    const { exports, main } = manifest(real) ?? {};
    const target = exports === undefined
      ? subpath === "." ? main ?? "./index.js" : subpath
      : hasSubpaths(exports)
        ? mapped(exports, subpath)
        : subpath === "." ? conditional(exports) : undefined;
    return target === undefined ? undefined : resolve(real, target);
  }

  /** Shipped source is under `src/` of a published package. A private one may keep tests there. */
  function isProduction(file: string) {
    const found = owner(dirname(file));
    return found !== undefined && manifest(found)!.private !== true && relative(found, file).split(sep)[0] === "src";
  }

  /** The file that an import names, `npm:<package>` for a `#` import of a package, or nothing. */
  function find(from: string, specifier: string) {
    const directory = dirname(from);
    let base: string | undefined;
    if (specifier.startsWith(".")) {
      base = resolve(directory, specifier);
    } else if (specifier.startsWith("#")) {
      const found = subpathImport(directory, specifier);
      if (found && !found.target.startsWith(".")) return "npm:" + found.target;
      base = found?.target.startsWith("./") ? resolve(found.owner, found.target) : undefined;
    } else {
      base = workspaceModule(directory, specifier);
    }
    if (base === undefined) return;
    // A `.js` specifier names the TypeScript source when one exists.
    const stem = base.replace(/\.(m?js|tsx?)$/, "");
    const exact = /\.m?js$/.test(base) ? [base] : [];
    const file = [stem + ".ts", stem + ".tsx", ...exact, base + "/index.ts"].find(existsSync);
    return file === undefined || isProduction(file) || isInstalled(file, directory) ? undefined : file;
  }

  return {
    resolve: find,
    read(file: string) {
      try {
        return readFileSync(file, "utf8");
      } catch {
        return undefined;
      }
    },
  };
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const hasSubpaths = (exports: unknown): exports is Record<string, unknown> =>
  isObject(exports) && Object.keys(exports).some(key => key.startsWith("."));

function ancestors(directory: string) {
  const all = [directory];
  for (let at = directory; dirname(at) !== at; at = dirname(at)) all.push(dirname(at));
  return all;
}

function realPath(path: string) {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
}

/** Whether a path enters a node_modules directory below what it shares with `directory`. */
function isInstalled(path: string, directory: string) {
  const from = realPath(directory).split(sep);
  const to = realPath(path).split(sep);
  const different = from.findIndex((part, index) => to[index] !== part);
  const shared = different < 0 ? from.length : different;
  return to.slice(Math.max(shared - 1, 0)).includes("node_modules");
}

/** The path that a target gives under `import` or `default`. */
function conditional(target: unknown): string | undefined {
  if (typeof target === "string") return target;
  if (!isObject(target)) return;
  return conditional(target.import) ?? conditional(target.default);
}

/** What an `exports` or `imports` map gives a subpath: an exact key, or a key with one `*`. */
function mapped(map: Record<string, unknown>, subpath: string) {
  if (Object.hasOwn(map, subpath)) return conditional(map[subpath]);
  for (const [pattern, target] of Object.entries(map)) {
    const star = pattern.indexOf("*");
    if (star < 0) continue;
    const prefix = pattern.slice(0, star);
    const suffix = pattern.slice(star + 1);
    if (subpath.length >= prefix.length + suffix.length && subpath.startsWith(prefix) && subpath.endsWith(suffix)) {
      return conditional(target)?.replaceAll("*", subpath.slice(prefix.length, subpath.length - suffix.length));
    }
  }
}
