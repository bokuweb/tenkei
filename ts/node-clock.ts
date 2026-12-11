import { AsyncLocalStorage, asyncWrapProviders, createHook } from "node:async_hooks";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { fileURLToPath } from "node:url";
import { promisify, types } from "node:util";

import { isConsoleForwarding, stdioAsyncIds } from "./node-stdio.ts";
import type { RequestOrigin } from "./node-stdio.ts";

export type NodeClockState = { clocked: boolean };

type ClockScope = {
  state: NodeClockState;
  resources: Set<number>;
  finished: boolean;
};

const clockScope = new AsyncLocalStorage<ClockScope>();
const requests = new Map<number, ClockScope>();
const providers = new Set(Object.keys(asyncWrapProviders));
providers.delete("PROMISE");
let activeScopes = 0;
let stdio: Set<number>;
let nativeLaunchSeen = false;

const trackerPath = fileURLToPath(import.meta.url);
const runnerModule = /\/node_modules\/(?:vitest|@vitest|vite|fast-check|@fast-check|tinypool|tinyspy|chai|@tanstack\/oracles)\//;

function hasApplicationFrame(): boolean {
  let stack: string | undefined;
  try {
    const previousLimit = Error.stackTraceLimit;
    let origin: Error;
    try {
      Error.stackTraceLimit = 50;
      origin = new Error();
    } finally {
      Error.stackTraceLimit = previousLimit;
    }
    stack = origin.stack;
  } catch {
    return true;
  }
  if (typeof stack !== "string") return true;

  const frames = stack.split("\n").slice(1);
  const files = frames
    .map((frame) => frame.match(/\((.*):\d+:\d+\)$/)?.[1] ?? frame.match(/^\s*at (?:async )?(.*):\d+:\d+$/)?.[1])
    .filter((file) => file !== undefined);
  return files.length === 0 || files.some((file) =>
    !file.startsWith("node:") && file !== import.meta.url && file !== trackerPath &&
    !runnerModule.test(file.replaceAll("\\", "/"))
  );
}

function markNativeLaunch(): void {
  const scope = clockScope.getStore();
  if (nativeLaunchSeen && (scope === undefined || scope.finished || scope.state.clocked)) return;
  if (!hasApplicationFrame()) return;

  nativeLaunchSeen = true;
  markClocked(scope);
}

function markClocked(scope = clockScope.getStore()): void {
  if (scope !== undefined && !scope.finished) scope.state.clocked = true;
}

const io = createHook({
  init(id, type, trigger) {
    const scope = clockScope.getStore() ?? requests.get(trigger);
    if (scope === undefined || scope.finished || scope.state.clocked) return;
    if (type === "Timeout") {
      markClocked(scope);
      return;
    }
    if (!providers.has(type)) return;
    if (type === "WRITEWRAP" && stdio.has(trigger)) {
      const origin: RequestOrigin = {};
      Error.captureStackTrace(origin);
      if (isConsoleForwarding(origin)) return;
    }
    requests.set(id, scope);
    scope.resources.add(id);
  },
  before(id) {
    const scope = requests.get(id);
    if (scope !== undefined) markClocked(scope);
  },
  destroy(id) {
    requests.get(id)?.resources.delete(id);
    requests.delete(id);
  },
});

/** Observe timing and native I/O owned by one synchronous or async Node route. */
export function withNodeClockTracking<T>(state: NodeClockState, run: () => T): T {
  installDateTracking();
  if (installHrtimeTracking()) syncBuiltinESMExports();
  if (activeScopes === 0) {
    stdio = stdioAsyncIds();
    io.enable();
  }
  activeScopes++;
  state.clocked ||= nativeLaunchSeen;
  const scope: ClockScope = { state, resources: new Set(), finished: false };
  function finish(): void {
    scope.finished = true;
    for (const id of scope.resources) requests.delete(id);
    scope.resources.clear();
    activeScopes--;
    if (activeScopes === 0) io.disable();
  }
  try {
    const result = clockScope.run(scope, run);
    if (types.isPromise(result)) return result.finally(finish) as T;
    finish();
    return result;
  } catch (error) {
    finish();
    throw error;
  }
}

function trackFunction<T extends Function>(
  original: T,
  mark: (args: unknown[]) => void = () => markClocked(),
): T {
  // exec and execFile's custom promisifiers call the original function.
  // A copy lets us wrap that entry point despite its non-writable descriptor.
  const custom = Object.getOwnPropertyDescriptor(original, promisify.custom);
  const target = typeof custom?.value === "function" && custom.value !== original
    ? copyWithTrackedPromisifier(original, custom, mark)
    : original;
  const tracked: T = new Proxy(target, {
    apply(_target, receiver, args) {
      mark(args);
      return Reflect.apply(original, receiver, args);
    },
    construct(_target, args, newTarget) {
      mark(args);
      return Reflect.construct(original, args, newTarget === tracked ? original : newTarget);
    },
  });
  return tracked;
}

function copyWithTrackedPromisifier<T extends Function>(
  original: T,
  custom: PropertyDescriptor,
  mark: (args: unknown[]) => void,
): T {
  const target = original.bind(undefined);
  const properties: PropertyDescriptorMap = Object.getOwnPropertyDescriptors(original);
  properties[promisify.custom] = { ...custom, value: trackFunction(custom.value, mark) };
  Object.defineProperties(target, properties);
  return target as T;
}

type FunctionMembers = Record<string, Function>;

function trackMethods(target: FunctionMembers, names: readonly string[], mark?: () => void): void {
  for (const name of names) target[name] = trackFunction(target[name], mark);
}

const functionSource = Function.prototype.toString;
let trackedDate: DateConstructor | undefined;
let trackedDateNow: DateConstructor["now"] | undefined;
let trackedHrtime: typeof process.hrtime | undefined;

function installDateTracking(): void {
  const current = Date;
  if (current !== trackedDate) {
    if (functionSource.call(current) !== "function Date() { [native code] }") return;
    trackedDate = new Proxy(current, {
      apply(target, receiver, args) {
        markClocked();
        return Reflect.apply(target, receiver, args);
      },
      construct(target, args, newTarget) {
        if (args.length === 0) markClocked();
        return Reflect.construct(target, args, newTarget);
      },
    });
    Date.prototype.constructor = trackedDate;
    globalThis.Date = trackedDate;
  }
  if (current.now !== trackedDateNow && functionSource.call(current.now) === "function now() { [native code] }") {
    current.now = trackedDateNow = trackFunction(current.now);
  }
}

function installHrtimeTracking(): boolean {
  const current = process.hrtime;
  // Sinon can install a fake before this module loads.
  if (current === trackedHrtime || Object.hasOwn(current, "clock")) return false;
  current.bigint = trackFunction(current.bigint);
  process.hrtime = trackedHrtime = trackFunction(current);
  return true;
}

// Install before application modules keep references to the clock functions.
function installClockTracking(): void {
  const require = createRequire(import.meta.url);
  installDateTracking();
  installHrtimeTracking();
  const hooks = require("node:perf_hooks");
  trackMethods(Object.getPrototypeOf(hooks.performance), ["now", "eventLoopUtilization"]);
  process.uptime = trackFunction(process.uptime);
  AbortSignal.timeout = trackFunction(AbortSignal.timeout);
  const timedWait = (args: unknown[]) => {
    if (args[3] !== undefined && args[3] !== Infinity) markClocked();
  };
  Atomics.wait = trackFunction(Atomics.wait, timedWait);
  const atomics = Atomics as typeof Atomics & { waitAsync?: Function };
  if (atomics.waitAsync !== undefined) atomics.waitAsync = trackFunction(atomics.waitAsync, timedWait);
  const temporal = (globalThis as { Temporal?: { Now: FunctionMembers } }).Temporal;
  if (temporal !== undefined) {
    const methods = Object.getOwnPropertyNames(temporal.Now).filter((key) => typeof temporal.Now[key] === "function");
    trackMethods(temporal.Now, methods);
  }

  trackMethods(require("node:os"), ["uptime"]);
  trackMethods(hooks, ["monitorEventLoopDelay"]);
  trackMethods(require("node:child_process"), [
    "spawn", "spawnSync", "exec", "execSync", "execFile", "execFileSync", "fork",
  ], markNativeLaunch);
  const threads = require("node:worker_threads") as typeof import("node:worker_threads");
  threads.Worker = trackFunction(threads.Worker, markNativeLaunch);
  threads.Worker.prototype.constructor = threads.Worker;
  syncBuiltinESMExports();
}

installClockTracking();
