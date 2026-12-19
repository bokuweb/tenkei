import { appendFileSync, writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import fc from "fast-check";
import OldQueue from "queueold";
import FixedQueue from "queuefixed";
import { afterAll, test } from "vitest";

const tenkei = process.env.ENGINE === "tenkei";
const api = tenkei ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const rare = process.env.JOB_PROFILE !== undefined;
const constructed = process.env.JOB_PROFILE === "constructed";
const runs = Number(process.env.JOB_RUNS ?? 32);
const trigger = rare ? 7777 : 4;
const jobs = fc.array(fc.integer({ min: 0, max: rare ? 9999 : 4 }), { minLength: 1, maxLength: 8 });
const arbitrary = tenkei ? api.fastCheckCampaign(params => fc.sample(jobs, params), jobs) : jobs;
const checked = {};
afterAll(() => writeFileSync(".generated/campaign.json", JSON.stringify(checked)));

const versions = process.env.FIXED_ONLY === "1" ? { fixed: FixedQueue } : { old: OldQueue, fixed: FixedQueue };
for (const [version, Queue] of Object.entries(versions)) {
  const id = "concurrency." + version;
  const observations = checked[version] = [];
  api.oracleProperty({
    id, timeout: 5000,
    law: {
      statement: "A single worker never runs two jobs at once",
      authority: "p-queue concurrency",
      limits: `Up to eight jobs. A value of ${trigger} adds a job from the active listener.`,
    },
    histories: {
      arbitrary, runs, fixedSeeds: [],
      ...(constructed && {
        bases: 3, drawnBases: 2,
        constructed: [
          { name: "plain", enters: ["plain"], build: h => [0, ...h.slice(0, 7)] },
          { name: "nested", enters: ["nested"], build: h => [...h.slice(0, 7), trigger] },
        ],
        states: ["plain", "nested"],
      }),
    },
    ...(constructed && { reached: h => [h.includes(trigger) ? "nested" : "plain"] }),
    model: () => 1,
    driver: async (history, publish) => {
      if (process.env.SIBLING_LOG) appendFileSync(process.env.SIBLING_LOG, JSON.stringify(history) + "\n");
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
        if (history[index++] === trigger && (process.env.JOB_REQUIRE_SECOND !== "1" || history[1] > 0)) nested.push(queue.add(work));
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
