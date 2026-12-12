import { AsyncLocalStorage } from "node:async_hooks";

const disabled = new AsyncLocalStorage<boolean>();

export function nodeInputTrackingEnabled(): boolean {
  return disabled.getStore() !== true;
}

export function withoutNodeInputTracking<T>(run: () => T): T {
  return disabled.run(true, run);
}
