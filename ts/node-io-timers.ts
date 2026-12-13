import { createHook } from "node:async_hooks";
import { clearImmediate, clearTimeout, setImmediate } from "node:timers";
import { fileURLToPath } from "node:url";
import { getCallSites } from "node:util";

const internal = new Set<string>();
for (const name of ["node-io-timers", "io-session", "io-channels", "node-io", "node-worker"]) {
  for (const ext of ["ts", "js"]) {
    const url = new URL(`./${name}.${ext}`, import.meta.url);
    internal.add(url.href);
    internal.add(fileURLToPath(url));
  }
}

function driverScheduled() {
  try {
    const frames = getCallSites(15, { sourceMap: false });
    const caller = frames.slice(2).find(({ scriptName }) =>
      scriptName !== "node:internal/async_hooks" && scriptName !== "node:internal/timers" &&
      scriptName !== "node:timers" && scriptName !== "node:timers/promises");
    return !caller || (!caller.scriptName.startsWith("node:") && !internal.has(caller.scriptName));
  } catch {
    return true;
  }
}

export function trackDriverTimers(owned: () => boolean, track: (pending: Promise<void>) => void): () => void {
  const timers = new Map<number, { cancel(): void; resolve(): void }>();
  let flushDestroyHooks: NodeJS.Immediate | undefined;
  let flushId: number | "scheduling" | undefined;
  const hook = createHook({
    init(id, type, _trigger, resource) {
      if (type !== "Timeout" && type !== "Immediate") return;
      if (flushId === "scheduling" && type === "Immediate") {
        flushId = id;
        return;
      }
      if (!owned() || !driverScheduled()) return;
      const cancel = type === "Immediate"
        ? () => clearImmediate(resource as NodeJS.Immediate)
        : () => clearTimeout(resource as NodeJS.Timeout);
      track(new Promise<void>(resolve => timers.set(id, { cancel, resolve })));
    },
    after(id) {
      if (id === flushId || !timers.size || flushDestroyHooks) return;
      flushId = "scheduling";
      flushDestroyHooks = setImmediate(() => { flushDestroyHooks = undefined; });
    },
    destroy(id) {
      const timer = timers.get(id);
      if (timer) {
        timers.delete(id);
        timer.resolve();
      }
    },
  }).enable();
  return () => {
    hook.disable();
    clearImmediate(flushDestroyHooks);
    for (const timer of timers.values()) {
      timer.cancel();
      timer.resolve();
    }
    timers.clear();
  };
}
