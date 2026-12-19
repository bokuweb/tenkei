import { parentPort } from "node:worker_threads";
import { setImmediate as turn } from "node:timers/promises";
import limitA from "limitA";
import limitB from "limitB";

async function observe({ version, history: { capacity, clear, jobs } }) {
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
      if (kind === "throw") throw new Error("job");
      if (kind === "reject") return Promise.reject(new Error("job"));
      return index;
    });
    if (failedRead && clear) limit.clearQueue();
    const result = await output.then(() => "ok", error => error.message);
    await turn();
    return { result, started, active: limit.activeCount, pending: limit.pendingCount, unhandled };
  } finally {
    process.off("unhandledRejection", onUnhandled);
  }
}

parentPort.on("message", async request => parentPort.postMessage(await observe(request)));
parentPort.postMessage("ready");
