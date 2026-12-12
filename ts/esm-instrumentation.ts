import { AsyncLocalStorage } from "node:async_hooks";
import { realpathSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { instrumentEsmComparisons, type EsmComparisonSite, type LogicalOperator } from "./esm-comparison-transform.ts";
import type { createMutationSwitch } from "./mutation.ts";

export type EsmInstrumentationTarget = {
  path: string;
  sites: readonly EsmComparisonSite[];
};

type Runtime = Pick<ReturnType<typeof createMutationSwitch>, "declare" | "choose">;
type Comparison = "===" | "!==" | "<" | "<=" | ">" | ">=";
type Scope = { id: string; runtime: Runtime; active: boolean };

const currentScope = new AsyncLocalStorage<Scope>();
const scopeParameter = "__tenkei_esm_scope";
let nextScopeId = 0;
let startupScope: Scope | undefined;

function activeScope(): Scope | undefined {
  const scoped = currentScope.getStore();
  return scoped?.active ? scoped : startupScope;
}

function registerEsmInstrumentation(
  runtime: Runtime,
  targets: readonly EsmInstrumentationTarget[],
) {
  const byPath = new Map<string, readonly EsmComparisonSite[]>();
  const declared = new Set<string>();
  for (const target of targets) {
    const path = realpathSync(target.path);
    if (byPath.has(path)) throw new Error(`Duplicate instrumentation target: ${path}`);
    byPath.set(path, target.sites);
    for (const site of target.sites) {
      if (declared.has(site.id)) throw new Error(`Duplicate instrumentation site: ${site.id}`);
      declared.add(site.id);
    }
  }
  for (const site of declared) runtime.declare(site);

  const unloaded = new Set(byPath.keys());
  const scope: Scope = { id: String(++nextScopeId), runtime, active: true };
  const helper = new URL("./esm-comparison-runtime.ts", import.meta.url);
  helper.searchParams.set(scopeParameter, scope.id);
  const selectedUrls = new Map<string, EsmInstrumentationTarget>();
  const isCurrent = () => activeScope() === scope;
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      const resolved = nextResolve(specifier, context);
      if (!isCurrent() || !resolved.url.startsWith("file:")) return resolved;
      const url = new URL(resolved.url);
      let path = fileURLToPath(url);
      if (!byPath.has(path)) {
        try {
          path = realpathSync(path);
        } catch {
          // An earlier loader can resolve a virtual URL with no corresponding file.
          return resolved;
        }
      }
      const sites = byPath.get(path);
      if (!sites) return resolved;
      // A cached plain import or a concurrent scope must not supply this module instance.
      url.search += `${url.search ? "&" : "?"}${scopeParameter}=${scope.id}`;
      selectedUrls.set(url.href, { path, sites });
      return { ...resolved, url: url.href };
    },
    load(url, context, nextLoad) {
      const loaded = nextLoad(url, context);
      if (!isCurrent()) return loaded;
      const target = selectedUrls.get(url);
      if (!target) return loaded;
      const { path, sites } = target;
      if (loaded.format !== "module" && loaded.format !== "module-typescript") {
        throw new Error(`Instrumentation requires ESM: ${path} (${loaded.format})`);
      }
      if (loaded.source == null) throw new Error(`No ESM source for instrumentation: ${path}`);
      const source = typeof loaded.source === "string"
        ? loaded.source
        : new TextDecoder("utf-8", { ignoreBOM: true }).decode(loaded.source);
      const transformed = instrumentEsmComparisons(source, path, sites, helper.href);
      unloaded.delete(path);
      return { ...loaded, source: transformed };
    },
  });

  return {
    scope,
    requireLoaded() {
      if (unloaded.size) throw new Error(`ESM instrumentation targets did not load in this scope: ${[...unloaded].join(", ")}`);
    },
    close() {
      scope.active = false;
      if (startupScope === scope) startupScope = undefined;
      hooks.deregister();
    },
  };
}

/** Enable instrumentation for an entry point that Node will import after a preload. */
export function installEsmInstrumentation(runtime: Runtime, targets: readonly EsmInstrumentationTarget[]) {
  if (startupScope !== undefined) throw new Error("Startup ESM instrumentation is already installed");
  const layer = registerEsmInstrumentation(runtime, targets);
  startupScope = layer.scope;
  return { requireLoaded: layer.requireLoaded, close: layer.close };
}

export async function withInstrumentedEsm<T>(
  runtime: Runtime,
  targets: readonly EsmInstrumentationTarget[],
  run: () => T,
): Promise<Awaited<T>> {
  const layer = registerEsmInstrumentation(runtime, targets);
  try {
    const result = await currentScope.run(layer.scope, run);
    layer.requireLoaded();
    return result;
  } finally {
    layer.close();
  }
}

const compare = {
  "===": (left: unknown, right: unknown) => left === right,
  "!==": (left: unknown, right: unknown) => left !== right,
  "<": (left: unknown, right: unknown) => (left as number) < (right as number),
  "<=": (left: unknown, right: unknown) => (left as number) <= (right as number),
  ">": (left: unknown, right: unknown) => (left as number) > (right as number),
  ">=": (left: unknown, right: unknown) => (left as number) >= (right as number),
};

const boundary = { "<": "<=", "<=": "<", ">": ">=", ">=": ">" } as const;
const swappedLogical = { "&&": "||", "||": "&&", "??": "&&" } as const;
const logicalContinues = {
  "&&": (value: unknown) => !!value,
  "||": (value: unknown) => !value,
  "??": (value: unknown) => value === null || value === undefined,
};

function hasCoercion(value: unknown): boolean {
  return (value !== null && typeof value === "object") || typeof value === "function";
}

export function bindEsmMutations(url: string) {
  const scopeId = new URL(url).searchParams.get(scopeParameter);
  function runtimeForScope(): Runtime | undefined {
    const scope = activeScope();
    return scope !== undefined && scope.id === scopeId ? scope.runtime : undefined;
  }
  return {
    compareEsmSite(site: string, operator: Comparison, left: unknown, right: unknown): boolean {
      const original = compare[operator](left, right);
      const runtime = runtimeForScope();
      if (runtime === undefined) return original;
      if (operator === "===" || operator === "!==") return runtime.choose(site, original, !original);
      // Object coercion can run application code. Preserve its original effects and result.
      const replacement = hasCoercion(left) || hasCoercion(right)
        ? original
        : compare[boundary[operator]](left, right);
      return runtime.choose(site, original, replacement);
    },
    negateEsmSite<T>(site: string, value: T): boolean | T {
      const original = !value;
      // An operand always differs from its boolean negation. Use its truthiness to select it.
      const decision = runtimeForScope()?.choose(site, original, !original) ?? original;
      return decision === original ? original : value;
    },
    booleanEsmSite(site: string, original: boolean): boolean {
      return runtimeForScope()?.choose(site, original, !original) ?? original;
    },
    logicalEsmSite(site: string, operator: LogicalOperator): (left: unknown) => [unknown] | undefined {
      const swapped = runtimeForScope()?.choose(site, false, true) ?? false;
      const continues = logicalContinues[swapped ? swappedLogical[operator] : operator];
      return (left) => continues(left) ? undefined : [left];
    },
    logicalValue<T>(result: [T]): T {
      return result[0];
    },
  };
}
