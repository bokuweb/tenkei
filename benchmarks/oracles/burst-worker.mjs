import { parentPort, workerData } from "node:worker_threads";
import { setImmediate as turn } from "node:timers/promises";
import limitA from "limitA";
import limitB from "limitB";

const clock = workerData.delayed ? await import("../../npm/dist/ts/clock.js") : undefined;

async function delayedJob(kind, index, delay) {
  for (let i = 0; i < delay; i++) await turn();
  if (kind === "reject") throw new Error("job");
  return index;
}

async function observe({ version, history: { capacity, clear, jobs, delay } }) {
  const limit = (version === "limitA" ? limitA : limitB)(capacity);
  const unhandled = [];
  const started = [];
  const input = jobs.map((kind, index) => ({ kind, index }));
  let failedRead = false;
  const read = jobs.indexOf("read");
  if (read >= 0) Object.defineProperty(input, read, {
    get() {
      failedRead = true;
      throw new Error("read");
    },
  });
  const onUnhandled = error => unhandled.push(error.message);
  process.on("unhandledRejection", onUnhandled);
  try {
    const output = limit.map(input, ({ kind, index }) => {
      started.push(index);
      if (delay) return delayedJob(kind, index, delay);
      if (kind === "throw") throw new Error("job");
      if (kind === "reject") return Promise.reject(new Error("job"));
      return index;
    });
    if (failedRead && clear) limit.clearQueue();
    const result = await output.then(() => "ok", error => error.message);
    await turn();
    const observation = {};
    if (clock) {
      observation.early = [...unhandled];
      observation.turns = 1 + await clock.waitForIdle(
        () => limit.activeCount === 0 && limit.pendingCount === 0, 4 * 6 + 1,
      );
    }
    return { result, started, active: limit.activeCount, pending: limit.pendingCount, unhandled, ...observation };
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
}

parentPort.on("message", async request => parentPort.postMessage(await observe(request)));
parentPort.postMessage("ready");
