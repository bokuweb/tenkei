import { readFileSync } from "node:fs";
import { createRequire, isBuiltin, type ResolveHookContext } from "node:module";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

type Source = "file" | "lstat" | "dirs";
type Manifest = { path: string; name?: string; imports?: Record<string, unknown>; exports?: unknown };

export function captureResolutionInputs(
  read: (path: string, source: Source) => void,
  incomplete: () => void,
) {
  const captured = new Map<string, Set<Source>>();
  const outcomes = new Map<string, string>();
  const manifests = new Map<string, Manifest | undefined>();

  // The caller verifies the deferred snapshots before closing the journal.
  function record(path: string, source: Source): void {
    let sources = captured.get(path);
    if (!sources) captured.set(path, sources = new Set());
    if (!sources.has(source)) {
      sources.add(source);
      read(path, source);
    }
  }

  function ancestors(start: string, visit: (path: string) => void): void {
    for (let path = start;; path = dirname(path)) {
      visit(path);
      if (dirname(path) === path) return;
    }
  }

  function packageScopes(file: string): void {
    ancestors(dirname(file), (directory) => record(join(directory, "package.json"), "file"));
  }

  function logicalPath(path: string): void {
    ancestors(path, (component) => record(component, "lstat"));
  }

  function candidate(path: string): void {
    logicalPath(path);
    for (const extension of [".js", ".json", ".node"]) record(path + extension, "lstat");
    record(join(path, "package.json"), "file");
    record(path, "dirs");
  }

  function nearestManifest(parent: string): Manifest | undefined {
    const start = dirname(parent);
    if (manifests.has(start)) return manifests.get(start);
    let result: Manifest | undefined;
    for (let directory = start;; directory = dirname(directory)) {
      const path = join(directory, "package.json");
      try {
        const data = JSON.parse(readFileSync(path, "utf8"));
        result = { path, name: data?.name, imports: data?.imports, exports: data?.exports };
        break;
      } catch (error) {
        const code = (error as NodeJS.ErrnoException).code;
        if (code !== "ENOENT" && code !== "ENOTDIR") throw error;
      }
      if (dirname(directory) === directory || basename(directory) === "node_modules") break;
    }
    manifests.set(start, result);
    return result;
  }

  function packageName(specifier: string): string {
    return specifier.split("/").slice(0, specifier.startsWith("@") ? 2 : 1).join("/");
  }

  function packages(specifier: string, parent: string): void {
    const name = packageName(specifier);
    for (const modules of createRequire(parent).resolve.paths(specifier) ?? []) {
      candidate(join(modules, name));
      if (name !== specifier) candidate(join(modules, specifier));
    }
  }

  function targets(value: unknown, manifest: Manifest, pattern: string, require: boolean): void {
    if (typeof value === "string") {
      const target = value.replaceAll("*", pattern);
      if (target.startsWith("./")) {
        const path = fileURLToPath(new URL(target, pathToFileURL(manifest.path)));
        if (require) candidate(path);
        else logicalPath(path);
      } else if (target.startsWith("#") || /^[a-z][a-z\d+.-]*:/i.test(target)) {
        incomplete();
      } else {
        packages(target, manifest.path);
      }
    } else if (value && typeof value === "object") {
      for (const entry of Object.values(value)) targets(entry, manifest, pattern, require);
    }
  }

  function mapTargets(map: Record<string, unknown>, key: string, manifest: Manifest, require: boolean): void {
    for (const [pattern, value] of Object.entries(map)) {
      if (pattern === key) targets(value, manifest, "", require);
      else {
        const star = pattern.indexOf("*");
        if (star === -1) continue;
        const prefix = pattern.slice(0, star);
        const suffix = pattern.slice(star + 1);
        if (key.length >= prefix.length + suffix.length && key.startsWith(prefix) && key.endsWith(suffix)) {
          targets(value, manifest, key.slice(prefix.length, key.length - suffix.length), require);
        }
      }
    }
  }

  function before(specifier: string, context: ResolveHookContext): void {
    if (isBuiltin(specifier)) return;
    try {
      const parent = context.parentURL?.startsWith("file:") ? fileURLToPath(context.parentURL) : undefined;
      if (parent) packageScopes(parent);
      const require = context.conditions.includes("require");
      if (specifier.startsWith("file:")) {
        logicalPath(fileURLToPath(specifier));
      } else if (isAbsolute(specifier)) {
        if (require) candidate(specifier);
        else logicalPath(specifier);
      } else if (specifier.startsWith("./") || specifier.startsWith("../")) {
        if (!parent) return;
        if (require) candidate(resolve(dirname(parent), specifier));
        else logicalPath(fileURLToPath(new URL(specifier, context.parentURL)));
      } else if (parent && specifier.startsWith("#")) {
        const manifest = nearestManifest(parent);
        if (manifest?.imports) mapTargets(manifest.imports, specifier, manifest, require);
        else incomplete();
      } else if (parent && !/^[a-z][a-z\d+.-]*:/i.test(specifier)) {
        packages(specifier, parent);
        const manifest = nearestManifest(parent);
        const name = packageName(specifier);
        if (manifest?.name === name && manifest.exports !== undefined) {
          const key = "." + specifier.slice(name.length);
          if (manifest.exports && typeof manifest.exports === "object" &&
              Object.keys(manifest.exports).some((entry) => entry.startsWith("."))) {
            mapTargets(manifest.exports as Record<string, unknown>, key, manifest, require);
          } else if (key === ".") {
            targets(manifest.exports, manifest, "", require);
          }
        }
      }
    } catch {
      incomplete();
    }
  }

  function after(specifier: string, context: ResolveHookContext, url: string | undefined): void {
    if (isBuiltin(specifier)) return;
    if (url === undefined) {
      incomplete();
      return;
    }
    const key = JSON.stringify([specifier, context.parentURL, [...context.conditions].sort()]);
    // Strip the per-scope query that Tenkei's mutation loader adds to a resolved URL.
    // The physical file still determines its package scope.
    try {
      const outcome = url.startsWith("file:") ? fileURLToPath(url) : url;
      if (outcomes.has(key) && outcomes.get(key) !== outcome) incomplete();
      outcomes.set(key, outcome);
      if (url.startsWith("file:")) packageScopes(fileURLToPath(url));
    } catch {
      incomplete();
    }
  }

  return { before, after };
}
