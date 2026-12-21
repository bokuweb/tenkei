import { writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import { afterAll, test } from "vitest";
import fc from "fast-check";
import Old from "queueold";
import Fixed from "queuefixed";

const local = process.env.ENGINE === "tenkei";
const api = !local ? await import("@tanstack/oracles")
  : process.env.LOCAL_CORE ? await import(process.env.LOCAL_CORE)
  : await import("../../../npm/dist/npm/oracle-core.js");
const Queue = process.env.VERSION === "before" ? Old : Fixed;
const id = process.env.ORACLE_PROPERTY;
const mode = process.env.OUTPUT_MODE;
const record = { mode, calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

async function starts(queue) {
  const order = [];
  let nested;
  queue.once("active", () => { nested = queue.add(async () => order.push(1)); });
  const first = queue.add(async () => order.push(0));
  await Promise.all([first, nested]);
  return order;
}

async function cancellation(queue) {
  const controller = new AbortController();
  const cancelled = Object.assign(new Error("Cancelled"), { code: "CANCELLED" });
  const timeout = Object.assign(new Error("Timeout"), { code: "ETIMEDOUT" });
  const job = queue.add(async () => {
    controller.abort(cancelled);
    await turn();
    throw timeout;
  }, { signal: controller.signal });
  const failure = await job.catch(error => error);
  await turn();
  if (failure !== cancelled && failure !== timeout) throw new Error("Unexpected job outcome");
  return failure;
}

const source = fc.constant({ concurrency: 1 });
api.oracleProperty({
  id,
  law: {
    statement: id === "fifo" ? "Start equal-priority jobs in enqueue order" : "Cancellation takes precedence over a later timeout",
    authority: "p-queue 9.3.5",
    limits: "One active listener or one cancellation at task start",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  async driver({ concurrency }, publish) {
    record.calls++;
    const queue = new Queue({ concurrency });
    if (id === "fifo") {
      const order = await starts(queue);
      record.raw = order.slice();
      publish(id, order);
    } else {
      const error = await cancellation(queue);
      record.raw = error.code;
      publish(id, mode === "project" ? error.code : error);
    }
  },
  model(_, [{ value }]) {
    if (id === "fifo") {
      if (mode === "count") return 2;
      return mode === "sort" ? value.sort() : value.toSorted();
    }
    return mode === "retry" ? false : "CANCELLED";
  },
  check(_, [{ value }], expected) {
    record.checks++;
    record.seen = id === "fifo" || mode === "project" ? value : value.code ?? null;
    const actual = mode === "retry" ? value.code === "ETIMEDOUT"
      : mode === "count" ? value.length : record.seen;
    const failure = api.differs(id, id, actual, expected);
    if (failure) record.index = 0;
    return failure ?? api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
