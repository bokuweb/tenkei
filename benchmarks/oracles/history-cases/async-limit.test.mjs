import assert from "node:assert/strict";
import { once } from "node:events";
import { Worker } from "node:worker_threads";
import { id } from "../async-limit.mjs";
import { registerAsync } from "../async-property.mjs";

registerAsync({
  id,
  statement: "Catching the map read error leaves no unhandled job rejection",
  authority: "p-limit map and caller error handling",
  limits: "One to three concurrent jobs followed by a throwing getter, one event loop turn per settlement",
  async run(input, publish, clock) {
    const worker = new Worker(new URL("../async-limit-worker.mjs", import.meta.url), {
      workerData: { version: process.env.VERSION, input },
      execArgv: ["--unhandled-rejections=throw"],
    });
    try {
      const [started] = await once(worker, "message");
      assert.deepEqual(started, input.map((_, i) => i));
      const deadlines = new Set();
      const due = [];
      for (const i of started) {
        clock.start(i);
        const [delay] = input[i];
        deadlines.add(delay);
        setTimeout(() => due.push(i), delay);
      }
      for (const at of [...deadlines].sort((a, b) => a - b)) {
        await clock.advanceTo(at);
        for (const i of due.splice(0)) {
          worker.postMessage(i);
          const [settled] = await once(worker, "message");
          assert.equal(settled.i, i);
          clock.complete(i);
          publish("settled", settled);
        }
      }
      return await clock.finish();
    } finally {
      await worker.terminate();
    }
  },
  judge(input, values) {
    return values.map(({ caught, unhandled }) => caught === "read" && unhandled.length === 0);
  },
});
