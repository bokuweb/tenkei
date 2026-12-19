import { writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import fc from "fast-check";
import OldQueue from "queueold";
import FixedQueue from "queuefixed";
import { afterAll, test } from "vitest";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const jobs = fc.array(fc.integer({ min: 0, max: 4 }), { minLength: 1, maxLength: 8 });
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(jobs, params)) : jobs;
const checked = {};
afterAll(() => writeFileSync(".generated/campaign.json", JSON.stringify(checked)));

for (const [version, Queue] of Object.entries({ old: OldQueue, fixed: FixedQueue })) {
  const id = "concurrency." + version;
  const observations = checked[version] = [];
  api.oracleProperty({
    id, timeout: 5000,
    law: {
      statement: "A single worker never runs two jobs at once",
      authority: "p-queue concurrency",
      limits: "Up to eight jobs. A value of four adds a job from the active listener.",
    },
    histories: { arbitrary, runs: 32, fixedSeeds: [] },
    model: () => 1,
    driver: async (history, publish) => {
      const queue = new Queue({ concurrency: 1 });
      let live = 0;
      let peak = 0;
      async function work() {
        peak = Math.max(peak, ++live);
        await turn();
        live--;
      }
      const nested = [];
      let index = 0;
      queue.on("active", () => {
        if (history[index++] === 4) nested.push(queue.add(work));
      });
      await Promise.all(history.map(() => queue.add(work)));
      await Promise.all(nested);
      publish("peak", peak);
    },
    check: (history, trace, expected) => {
      const peak = trace[0].value;
      observations.push({ history, peak });
      return api.differs("peak", id, peak, expected, "CONCURRENCY_LIMIT") ?? api.pass;
    },
  }, (name, body, timeout) => test(name, body, timeout));
}
