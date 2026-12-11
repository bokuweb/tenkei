import { AsyncLocalStorage, createHook } from "node:async_hooks";
import { performance } from "node:perf_hooks";
import { clearInterval, clearTimeout, setInterval, setTimeout } from "node:timers";

type NodeTimer = {
  _idleStart?: unknown;
  _idleTimeout?: unknown;
  _destroyed?: unknown;
};

type RequestOrigin = { stack?: string };

type Resource =
  | { kind: "timer"; timer: NodeTimer }
  | { kind: "request"; pending: boolean; stdioOrigin?: RequestOrigin }
  | { kind: "effect" };

type ProgressOptions = {
  idleMs: number;
  horizonMs: number;
  onIdle(elapsedMs: number): void;
};

function timerStart(timer: object): number | undefined {
  const { _idleStart: start } = timer as NodeTimer;
  if (typeof start === "number" && Number.isSafeInteger(start) && start >= 0) return start;
}

function timerDue(timer: NodeTimer): number | undefined {
  const start = timerStart(timer);
  const delay = timer._idleTimeout;
  if (start !== undefined && typeof delay === "number" && Number.isFinite(delay) && delay >= 0) {
    return start + Math.trunc(delay);
  }
}

function currentTimerTime(): number | undefined {
  // Node timestamps each new timer with freshly read libuv time. The
  // sampler's own deadline can be stale after a long event-loop delay.
  const probe = setTimeout(() => {}, 1);
  const start = timerStart(probe);
  clearTimeout(probe);
  return start === undefined ? undefined : start + 1;
}

function stdioAsyncIds(): Set<number> {
  const ids = new Set<number>();
  for (const stream of [process.stdout, process.stderr]) {
    const handle = (stream as { _handle?: { getAsyncId?(): unknown } })._handle;
    const id = handle?.getAsyncId?.();
    if (typeof id === "number") ids.add(id);
  }
  return ids;
}

const oneShot = new Set([
  "Immediate", "TickObject", "Microtask",
  "FSREQCALLBACK", "FSREQPROMISE", "FILEHANDLECLOSEREQ",
  "GETADDRINFOREQWRAP", "GETNAMEINFOREQWRAP", "QUERYWRAP",
  "PIPECONNECTWRAP", "TCPCONNECTWRAP", "UDPSENDWRAP", "WRITEWRAP", "SHUTDOWNWRAP",
]);

function isConsoleForwarding(origin: RequestOrigin | undefined): boolean {
  try {
    return typeof origin?.stack === "string"
      && /\bnode:internal\/console\/constructor:\d+:\d+\)?\s*$/m.test(origin.stack);
  } catch {
    return false;
  }
}

/**
 * Track a Node test's timers and async effects until its result settles.
 *
 * Dependencies must start in this scope. The caller decides what to do with a
 * single idle notification. The host deadline still applies when the event
 * loop is blocked or a live effect cannot be identified.
 */
export async function trackNodeProgress<T>(
  run: () => T | PromiseLike<T>,
  { idleMs, horizonMs, onIdle }: ProgressOptions,
): Promise<T> {
  if (!Number.isFinite(idleMs) || idleMs <= 0 || !(horizonMs >= 0)) {
    throw new RangeError("Invalid Node progress timing");
  }
  const owned = new Map<number, Resource>();
  const scope = new AsyncLocalStorage<boolean>();
  // Resolve the runner streams before entering the test's context. A write
  // belongs to the stream's native trigger even if called by the test.
  const stdio = stdioAsyncIds();
  let since: number | undefined;
  let reported = false;
  const hook = createHook({
    init(id, type, trigger, resource) {
      if (type === "PROMISE") return;
      if (!scope.getStore() && !owned.has(trigger)) return;
      if (type === "Timeout") {
        owned.set(id, { kind: "timer", timer: resource as NodeTimer });
      } else if (type === "WRITEWRAP" && stdio.has(trigger)) {
        const stdioOrigin: RequestOrigin = {};
        Error.captureStackTrace(stdioOrigin);
        owned.set(id, { kind: "request", pending: true, stdioOrigin });
      } else {
        owned.set(id, oneShot.has(type) ? { kind: "request", pending: true } : { kind: "effect" });
        since = undefined;
      }
    },
    before(id) {
      const resource = owned.get(id);
      if (!resource) return;
      since = undefined;
      if (resource.kind === "request") resource.pending = false;
    },
    destroy(id) {
      owned.delete(id);
    },
  });

  const sampler = setInterval(() => {
    if (reported) return;
    // Read both timers in the same Node clock. An unfamiliar timer shape
    // cannot establish that nothing is due.
    const now = currentTimerTime();
    if (now === undefined) return;
    for (const resource of owned.values()) {
      if (resource.kind === "request" && (!resource.pending || isConsoleForwarding(resource.stdioOrigin))) continue;
      if (resource.kind === "timer") {
        if (resource.timer._destroyed === true) continue;
        const due = timerDue(resource.timer);
        if (due !== undefined && due - now > horizonMs) continue;
      }
      since = undefined;
      return;
    }
    const elapsed = performance.now();
    since ??= elapsed;
    if (elapsed - since < idleMs) return;
    reported = true;
    onIdle(elapsed - since);
  }, Math.min(50, idleMs));
  try {
    hook.enable();
    return await scope.run(true, run);
  } finally {
    clearInterval(sampler);
    hook.disable();
    scope.disable();
    owned.clear();
  }
}
