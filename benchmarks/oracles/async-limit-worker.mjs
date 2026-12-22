import assert from "node:assert/strict";
import { once } from "node:events";
import { setImmediate as turn } from "node:timers/promises";
import { parentPort, workerData } from "node:worker_threads";
import limitA from "limitA";
import limitB from "limitB";

const { version, input } = workerData;
const limit = (version === "before" ? limitA : limitB)(input.length);
const gates = input.map(() => Promise.withResolvers());
const jobs = input.map((_, i) => i);
Object.defineProperty(jobs, input.length, { get() { throw new Error("read"); } });

const unhandled = [];
process.on("unhandledRejection", error => unhandled.push(error.message));
const started = [];
const caught = await limit.map(jobs, i => {
  started.push(i);
  return gates[i].promise;
}).catch(error => error.message);
parentPort.postMessage(started);

for (let remaining = input.length; remaining > 0; remaining--) {
  const [i] = await once(parentPort, "message");
  if (input[i][1] === "reject") gates[i].reject(new Error("job-" + i));
  else gates[i].resolve(i);
  // Let Node report unhandled rejections before acknowledging this settlement.
  await turn();
  assert.equal(limit.activeCount, remaining - 1);
  assert.equal(limit.pendingCount, 0);
  parentPort.postMessage({ i, caught, unhandled: unhandled.splice(0) });
}
