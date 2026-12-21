import { writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import { afterAll, test, vi } from "vitest";
import fc from "fast-check";
import Old from "queueold";
import Fixed from "queuefixed";
import { fixedWindowBurst, burstStarts } from "./immutable.mjs";

const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const Queue = process.env.VERSION === "before" ? Old : Fixed;
const id = process.env.ORACLE_PROPERTY;
const options = { interval: 100, intervalCap: 2 };
const source = fixedWindowBurst(options, id !== "sampled");
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: id === "count" ? "Start every job" : "Start each job in the earliest available fixed window",
    authority: "p-queue README, strict option, default fixed windows",
    limits: "Three instant jobs, two slots per 100 ms, no competing work",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  async driver(input, publish) {
    record.calls++;
    record.input = input.slice();
    const epoch = 1000;
    vi.useFakeTimers({ now: epoch, toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    try {
      const queue = new Queue(options);
      const jobs = [];
      for (const [i, at] of input.entries()) {
        vi.advanceTimersByTime(epoch + at - Date.now());
        jobs.push(queue.add(async () => publish("start", [i, Date.now() - epoch])));
        await turn();
      }
      vi.advanceTimersByTime(options.interval);
      await Promise.all(jobs);
      await queue.onIdle();
      record.completed = jobs.length;
    } finally {
      vi.useRealTimers();
    }
  },
  model: input => burstStarts(options, input).map((at, i) => [i, at]),
  check(_, trace, expected) {
    record.checks++;
    const actual = trace.map(o => o.value);
    record.actual = actual;
    record.expected = expected;
    const count = api.differs("start", id, actual.length, expected.length);
    if (count || id === "count") {
      if (count) record.index = Math.min(actual.length, expected.length);
      return count ?? api.pass;
    }
    for (const [i, value] of expected.entries()) {
      const failure = api.differs("start", id, actual[i], value);
      if (failure) {
        record.index = i;
        return failure;
      }
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
