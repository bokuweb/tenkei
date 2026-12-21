import { once } from "node:events";
import { writeFileSync } from "node:fs";
import { Worker } from "node:worker_threads";
import fc from "fast-check";
import { afterAll, beforeAll, test } from "vitest";
import { model, profiles } from "../burst.mjs";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const version = process.env.VERSION === "before" ? "limitA" : "limitB";
const id = process.env.ORACLE_PROPERTY;
const draws = fc.array(profiles.burst.histories, { minLength: 2, maxLength: 2 });
const source = draws.map(input => {
  if (id === "paired") {
    const index = input.findIndex(history => history.jobs.length >= 2);
    return input.map((history, i) => i === index
      ? { ...history, jobs: ["reject", "read", ...history.jobs.slice(2)] }
      : history);
  }
  if (id !== "swap") return input;
  return input.map(history => {
    const [first, second, ...rest] = history.jobs;
    return first === "read" && ["throw", "reject"].includes(second)
      ? { ...history, jobs: [second, first, ...rest] }
      : history;
  });
});
const record = { calls: 0, checks: 0 };
let worker;
beforeAll(async () => {
  worker = new Worker(new URL("../burst-worker.mjs", import.meta.url), {
    workerData: { delayed: false }, execArgv: ["--unhandled-rejections=throw"],
  });
  await once(worker, "message");
});
afterAll(async () => {
  await worker.terminate();
  writeFileSync(process.env.RECORD, JSON.stringify(record));
});

api.oracleProperty({
  id,
  law: {
    statement: "Catching map errors leaves no unhandled job rejection",
    authority: "p-limit map and caller error handling",
    limits: "Two batches of up to eight jobs, observed after one event loop turn",
  },
  histories: {
    arbitrary: tenkei ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  async driver(input, publish) {
    record.calls++;
    record.input = structuredClone(input);
    for (const history of input) {
      worker.postMessage({ version, history });
      const [actual] = await once(worker, "message");
      publish("settled", actual);
    }
  },
  model: input => input.map(model),
  check(_, trace, expected) {
    record.checks++;
    record.actual = trace.map(o => o.value);
    for (const [i, value] of expected.entries()) {
      const failure = api.differs("settled", id, record.actual[i], value);
      if (failure) {
        record.index = i;
        return failure;
      }
    }
    return api.pass;
  },
}, (name, body, timeout) => test(name, body, timeout));
