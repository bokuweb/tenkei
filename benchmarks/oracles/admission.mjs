import { setImmediate as turn } from "node:timers/promises";
import fc from "fast-check";

export const seeds = [1, 42, 20261108];
export const runs = 128;
export const faults = ["skipClear", "skipResize", "skipFinish"];
export const commands = fc.array(fc.constantFrom("add", "add", "finish", "clear", "one", "three"),
  { minLength: 2, maxLength: 16 });

export function model(history) {
  const waiting = [];
  const active = [];
  let limit = 2;
  return history.map((command, i) => {
    switch (command) {
      case "add": waiting.push(i); break;
      case "finish": active.shift(); break;
      case "clear": waiting.length = 0; break;
      case "one": limit = 1; break;
      case "three": limit = 3; break;
    }
    while (waiting.length && active.length < limit) active.push(waiting.shift());
    return { running: [...active], count: active.length, pending: waiting.length };
  });
}

export async function observe(create, fault, history) {
  const limit = create(2);
  const running = new Map();
  const snapshots = [];
  try {
    for (const [i, command] of history.entries()) {
      if (command === "add") {
        limit(async () => {
          await new Promise(resolve => running.set(i, resolve));
          running.delete(i);
        });
      } else if (command === "finish" && fault !== "skipFinish") {
        running.values().next().value?.();
      } else if (command === "clear" && fault !== "skipClear") {
        limit.clearQueue();
      } else if ((command === "one" || command === "three") && fault !== "skipResize") {
        limit.concurrency = command === "one" ? 1 : 3;
      }
      await turn();
      snapshots.push({ running: [...running.keys()], count: limit.activeCount, pending: limit.pendingCount });
    }
    return snapshots;
  } finally {
    limit.clearQueue();
    for (const finish of running.values()) finish();
    await turn();
  }
}
