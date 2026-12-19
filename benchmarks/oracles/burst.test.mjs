import { writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { Worker } from "node:worker_threads";
import { once } from "node:events";
import { afterAll, beforeAll, test } from "vitest";
import fc from "fast-check";
import { histories as immediateHistories, delayedHistories, model } from "./burst.mjs";

const delayed = process.env.BURST_DELAYED === "1";
const histories = delayed ? delayedHistories : immediateHistories;
const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(histories, params)) : histories;
const records = {};
let worker;
let start;
beforeAll(async () => {
  worker = new Worker(new URL("./burst-worker.mjs", import.meta.url), { workerData: { delayed }, execArgv: ["--unhandled-rejections=throw"] });
  await once(worker, "message");
  start = performance.now();
});
afterAll(async () => {
  const suiteMs = performance.now() - start;
  await worker.terminate();
  writeFileSync(".generated/burst.json", JSON.stringify({ records, suiteMs }));
});

for (const version of process.env.FIXED_ONLY === "1" ? ["limitB"] : ["limitA", "limitB"]) {
  for (const mode of [delayed ? "early" : "result", "full"]) {
    const id = version + "." + mode;
    const seen = records[id] = [];
    api.oracleProperty({
      id, timeout: 5000,
      law: {
        statement: "Catching a failed map leaves no unhandled job rejection",
        authority: "p-limit map and caller error handling",
        limits: "One array, up to eight jobs, optional clear immediately after a failed read",
      },
      histories: { arbitrary, runs: 128, fixedSeeds: [] },
      model,
      driver: async (history, publish) => {
        worker.postMessage({ version, history });
        const [actual] = await once(worker, "message");
        publish("settled", actual);
      },
      check: (history, trace, expected) => {
        const actual = trace[0].value;
        seen.push({ history, actual });
        const observed = delayed ? (mode === "early" ? actual.early : actual.unhandled)
          : mode === "result" ? actual.result : actual;
        const wanted = delayed ? expected.unhandled : mode === "result" ? expected.result : expected;
        return isDeepStrictEqual(observed, wanted) ? api.pass
          : api.differs("settled", id, observed, wanted, "MAP_FAILURE");
      },
    }, (name, body, timeout) => test(name, body, timeout));
  }
}
