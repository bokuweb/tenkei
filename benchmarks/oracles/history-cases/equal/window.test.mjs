import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, test, vi } from "vitest";
import Old from "queuefixed";
import Fixed from "p-queue";

const local = process.env.ENGINE === "tenkei";
const clockName = process.env.HISTORY_CLOCK;
const loadLocal = () => import("../../../../npm/dist/npm/oracle-core.js");
const loadUpstream = () => import("@tanstack/oracles");
const api = await (local ? loadLocal() : loadUpstream());
const clockApi = await (clockName === "vitest" ? import("../../../../npm/dist/npm/vitest.js")
  : clockName === "tenkei" || clockName === "deferred" ? loadLocal() : loadUpstream());
const Queue = process.env.VERSION === "before" ? Old : Fixed;
const id = "window";
const epoch = 1000;
const interval = 100;
const source = fc.constant(Object.freeze(JSON.parse(process.env.ARRIVALS)));
const record = { calls: 0, checks: 0, added: [], started: [] };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: "Start at most one job per fixed 100 ms window",
    authority: "p-queue intervalCap, fixed window mode",
    limits: "Three or four instant jobs with the first job at time zero",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  async driver(input, publish) {
    record.calls++;
    record.input = input.slice();
    const options = { now: epoch, maxTimers: 20 };
    if (clockName === "deferred") options.nestedZeroDelayMs = 1;
    const clock = clockApi.useOracleClock(options);
    try {
      if (clockName === "tanstack") vi.setSystemTime(epoch);
      const queue = new Queue({ intervalCap: 1, interval });
      const jobs = input.map(async (at, i) => {
        await new Promise(resolve => setTimeout(resolve, at));
        record.added.push([i, Date.now() - epoch]);
        await queue.add(async () => {
          const start = [i, Date.now() - epoch];
          record.started.push(start.slice());
          publish("start", start);
        });
      });
      if (clock.advanceBy) await clock.advanceBy(400);
      else await vi.advanceTimersByTimeAsync(400);
      await Promise.all(jobs);
      await queue.onIdle();
      record.completed = jobs.length;
    } finally {
      clock.release();
    }
  },
  model(input) {
    record.modelInput = input.slice();
    return 1;
  },
  check(input, trace, cap) {
    record.checks++;
    record.checkInput = input.slice();
    record.seen = trace.map(({ value }) => value);
    const counts = new Map();
    for (const [i, [, at]] of record.seen.entries()) {
      const window = Math.floor(at / interval);
      const count = (counts.get(window) ?? 0) + 1;
      if (count > cap) {
        record.index = i;
        return api.violation("start", "too many starts in one window", id, { actual: count, expected: cap });
      }
      counts.set(window, count);
    }
    return api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
