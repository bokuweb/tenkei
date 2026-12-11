import { createHash } from "node:crypto";
import { isMainThread } from "node:worker_threads";

import { nodeInputTrackingEnabled } from "./node-input-scope.ts";

const runnerVariables = [
  "NODE_OPTIONS",
  "RUST_TEST_NOCAPTURE",
  "TENKEI_ORACLE_ACTIVE_MUTATION",
  "TENKEI_ORACLE_CALL_BUDGET_FILE",
  "TENKEI_ORACLE_CALL_CUT_FILE",
  "TENKEI_ORACLE_DESCENDANT_CONTEXT",
  "TENKEI_ORACLE_ESM_PRELOAD",
  "TENKEI_ORACLE_NODE_INPUTS_FILE",
  "TENKEI_ORACLE_OBSERVATIONS_FILE",
  "TENKEI_ORACLE_PROGRESS_CUT_FILE",
  "TENKEI_ORACLE_PROGRESS_PLAN_FILE",
  "TENKEI_ORACLE_RUNTIME_FILE",
  "TENKEI_ORACLE_RUNTIME_SITES",
] as const;

export type EnvironmentEntry =
  | { kind: "env"; name: string; digest: string; exact?: true }
  | { kind: "env_keys"; digest: string; ignored: string[] };

const validName = (name: PropertyKey): name is string =>
  typeof name === "string" && name.length > 0 && !name.includes("=") && !name.includes("\0");

const byteOrder = (left: string, right: string) => Buffer.compare(Buffer.from(left), Buffer.from(right));

function assignedValue(value: unknown): string | undefined {
  // Inspect only values whose conversion cannot call application code a second time.
  if ((value !== null && typeof value === "object") || typeof value === "function" || typeof value === "symbol") {
    return undefined;
  }
  return Buffer.from(String(value).split("\0", 1)[0]).toString();
}

export function installEnvironmentCapture(record: (entry: EnvironmentEntry) => void, incomplete: () => void): void {
  const insensitive = process.platform === "win32" && isMainThread;
  const exact = process.platform === "win32" && !isMainThread;
  // Native lookup handles Windows casing. Only coalesce ASCII aliases in local bookkeeping.
  const canonical = (name: string) => insensitive && /^[\x00-\x7f]*$/.test(name) ? name.toUpperCase() : name;
  const environment = process.env;
  const reserved = new Set<string>(runnerVariables);
  const owned = new Map<string, string | undefined>();
  const observed = new Map<string, string>();
  let lastListing: string | undefined;

  const valueOf = (name: string): string | undefined =>
    Object.hasOwn(environment, name) ? environment[name] : undefined;

  const ownValue = (name: string, value: string | undefined) => owned.has(name) && owned.get(name) === value;

  function observableName(key: PropertyKey): string | undefined {
    if (!nodeInputTrackingEnabled() || !validName(key)) return undefined;
    return reserved.has(canonical(key)) ? undefined : key;
  }

  function observe(name: string | undefined, value: unknown): void {
    if (name === undefined) return;
    const text = typeof value === "string" ? value : undefined;
    const lookup = canonical(name);
    if (ownValue(lookup, text)) return;
    const digest = text === undefined ? "missing" : createHash("sha256").update("=").update(text).digest("hex");
    if (observed.get(lookup) === digest) return;
    observed.set(lookup, digest);
    record({ kind: "env", name, digest, ...(exact ? { exact: true } : {}) });
  }

  function observeKeys(keys: (string | symbol)[]): void {
    if (!nodeInputTrackingEnabled()) return;
    const actual = new Set(keys.filter((key): key is string => typeof key === "string").map(canonical));
    const ignored = new Set<string>(runnerVariables);
    for (const [name, value] of owned) {
      if ((value !== undefined) === actual.has(name) && valueOf(name) === value) ignored.add(name);
    }
    const names: string[] = [];
    for (const key of keys) {
      if (typeof key !== "string") continue;
      if (!validName(key)) {
        incomplete();
        return;
      }
      if (ignored.has(canonical(key))) ignored.add(key);
      else names.push(key);
    }
    const digest = createHash("sha256").update(names.sort(byteOrder).join("\0")).digest("hex");
    const entry = { kind: "env_keys", digest, ignored: [...ignored].sort(byteOrder) } as const;
    const identity = JSON.stringify(entry);
    if (identity === lastListing) return;
    lastListing = identity;
    record(entry);
  }

  function remember(key: PropertyKey, value: string | undefined, removed = false): void {
    if (!validName(key)) return;
    const name = canonical(key);
    if (reserved.has(name)) return;
    if (value !== undefined || removed) owned.set(name, value);
    else owned.delete(name);
  }

  const captured: NodeJS.ProcessEnv = new Proxy(environment, {
    get(target, key, receiver) {
      const value = Reflect.get(target, key, receiver);
      observe(observableName(key), value);
      return value;
    },
    has(target, key) {
      const present = Reflect.has(target, key);
      const name = observableName(key);
      if (name !== undefined) {
        const value = present ? valueOf(name) : undefined;
        if (present && value === undefined && !Object.hasOwn(Object.prototype, key)) incomplete();
        else observe(name, value);
      }
      return present;
    },
    getOwnPropertyDescriptor(target, key) {
      const descriptor = Reflect.getOwnPropertyDescriptor(target, key);
      observe(observableName(key), descriptor?.value);
      return descriptor;
    },
    ownKeys(target) {
      const keys = Reflect.ownKeys(target);
      observeKeys(keys);
      return keys;
    },
    set(target, key, value, receiver) {
      const direct = receiver === captured || receiver === target;
      const success = Reflect.set(target, key, value, direct ? target : receiver);
      if (success && direct) remember(key, assignedValue(value));
      return success;
    },
    deleteProperty(target, key) {
      const success = Reflect.deleteProperty(target, key);
      if (success) remember(key, undefined, true);
      return success;
    },
    defineProperty(target, key, descriptor) {
      const success = Reflect.defineProperty(target, key, descriptor);
      if (success) remember(key, assignedValue(descriptor.value));
      return success;
    },
  });

  process.env = captured;
  process.prependOnceListener("exit", () => {
    if (process.env !== captured) incomplete();
  });
}
