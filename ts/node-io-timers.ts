import { createHook } from "node:async_hooks";
import { clearImmediate, clearTimeout, setImmediate } from "node:timers";
import { fileURLToPath } from "node:url";
import { getCallSites } from "node:util";
import type { Session } from "./io-session.ts";

type TrackedTimer = {
  resource: object;
  slot: "_onTimeout" | "_onImmediate";
  cancel(): void;
  resolve(): void;
};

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

export function trackDriverTimers(owned: () => boolean, io: Pick<Session, "track" | "callback">): () => void {
  const timers = new Map<number, TrackedTimer>();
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
      const slot = type === "Immediate" ? "_onImmediate" : "_onTimeout";
      io.track(new Promise<void>(resolve => timers.set(id, { resource, slot, cancel, resolve })));
    },
    before(id) {
      const timer = timers.get(id);
      if (!timer) return;
      const { resource, slot, cancel } = timer;
      // A flush already in this check phase can run before Node delivers the Immediate's destroy hook.
      if (slot === "_onImmediate" && flushDestroyHooks) {
        clearImmediate(flushDestroyHooks);
        flushDestroyHooks = undefined;
      }
      const descriptor = Object.getOwnPropertyDescriptor(resource, slot);
      if (!descriptor?.writable || typeof descriptor.value !== "function") return;
      const callback = descriptor.value;
      Reflect.defineProperty(resource, slot, {
        value(this: unknown, ...args: unknown[]) {
          Reflect.defineProperty(resource, slot, { value: callback });
          io.callback(() => Reflect.apply(callback, this, args), cancel);
        },
      });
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
