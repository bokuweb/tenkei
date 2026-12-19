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

async function observe({ version, history: { capacity, clear, jobs, delay, gap = 0 } }) {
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
  async function submit() {
    for (let i = 0; i < gap; i++) await turn();
    const output = limit.map(input, ({ kind, index }) => {
      started.push(index);
      if (delay) return delayedJob(kind, index, delay);
      if (kind === "throw") throw new Error("job");
      if (kind === "reject") return Promise.reject(new Error("job"));
      return index;
    });
    if (failedRead && clear) limit.clearQueue();
    if (workerData.dual) return output;
    return output.then(() => "ok", error => error.message);
  }
  const idle = () => limit.activeCount === 0 && limit.pendingCount === 0;
  try {
    const observation = {};
    let result;
    if (gap) {
      await limit(() => undefined);
      const producer = submit();
      if (workerData.dual) {
        const producers = [producer];
        const early = clock.waitForIdle(idle, 30, { producers }).catch(error => {
          observation.early = [...unhandled];
          observation.firstError = error.message;
        });
        const report = await clock.settleQueue(idle, 30, producers);
        await early;
        observation.turns = report.turns;
        const [submission] = report.producers;
        result = submission.status === "rejected" ? submission.reason.message : "ok";
      } else {
        const early = clock.waitForIdle(idle, 30).then(turns => {
          observation.early = [...unhandled];
          observation.queueOnlyTurns = turns;
        });
        observation.turns = await clock.waitForIdle(idle, 30, { producers: [producer] });
        await early;
        result = await producer;
      }
    } else {
      result = await submit();
      await turn();
      if (clock) {
        observation.early = [...unhandled];
        observation.turns = 1 + await clock.waitForIdle(idle, 4 * 6 + 1);
      }
    }
    return { result, started, active: limit.activeCount, pending: limit.pendingCount, unhandled, ...observation };
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
}

parentPort.on("message", async request => parentPort.postMessage(await observe(request)));
parentPort.postMessage("ready");
