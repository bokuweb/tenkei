import oldQueue from "queueold";
import fixedQueue from "queuefixed";
import { setImmediate as turn } from "node:timers/promises";
import fc from "fast-check";
import old from "dayold";
import fixed from "dayfixed";
import oldDuration from "dayold/plugin/duration.js";
import fixedDuration from "dayfixed/plugin/duration.js";
import qsOld from "qsold";
import qsFixed from "qsfixed";

old.extend(oldDuration);
fixed.extend(fixedDuration);
export const subjects = { old: { date: old, qs: qsOld, Queue: oldQueue }, fixed: { date: fixed, qs: qsFixed, Queue: fixedQueue } };

export const cases = {
  partial: {
    expected: 430 * 60_000,
    run: ({ date }) => date(0).add(date.duration({ hours: 7, minutes: 10 })).valueOf(),
  },
  months: {
    expected: (2 * 365 + 25 * 12) / 12,
    run: ({ date }) => date.duration("P2M3W4D").asDays(),
  },
  marker: {
    expected: true,
    run: ({ date }) => date.isDayjs({ $isDayjsObject: true }),
  },
  filter: {
    expected: "a=b",
    run: ({ qs }) => qs.stringify({ a: "b", false: {} }, {
      filter: ["a", false, null], allowDots: true, encodeDotInKeys: true,
    }),
  },
  reentrant: {
    expected: 1,
    async run({ Queue }) {
      const queue = new Queue({ concurrency: 1 });
      let peak = 0;
      let running = 0;
      async function work() {
        peak = Math.max(peak, ++running);
        await turn();
        running--;
      }
      let nested;
      queue.once("active", () => { nested = queue.add(work); });
      const first = queue.add(work);
      await Promise.all([first, nested]);
      return peak;
    },
  },
  drained: {
    expected: true,
    async run({ Queue }) {
      const queue = new Queue({ autoStart: false });
      const gate = Promise.withResolvers();
      const job = queue.add(() => gate.promise);
      let notified = false;
      const notification = queue.onSizeLessThan(1).then(() => { notified = true; });
      queue.start();
      await turn();
      const beforeCompletion = notified;
      gate.resolve();
      await Promise.all([job, notification]);
      return beforeCompletion;
    },
  },
  aborted: {
    expected: "cancelled",
    async run({ Queue }) {
      const queue = new Queue({ concurrency: 1 });
      const controller = new AbortController();
      const reason = new Error("cancelled");
      const gate = Promise.withResolvers();
      const job = queue.add(() => {
        controller.abort(reason);
        return gate.promise;
      }, { signal: controller.signal });
      const outcome = job.catch(error => {
        if (error !== reason) throw error;
        return reason.message;
      });
      await turn();
      gate.resolve("completed");
      return outcome;
    },
  },
  rounded: {
    expected: 12,
    run: ({ date }) => Math.floor(date.duration("P2M3W4D").asWeeks()),
  },
};

export function observe(example, subject) {
  try {
    return example.run(subject);
  } catch (error) {
    if (!(error instanceof TypeError) ||
        !error.message.includes("prefix.replace")) throw error;
    return { error: error.message };
  }
}


export const seed = 42;
export const inputs = fc.sample(fc.record({
  hours: fc.integer({ min: 0, max: 23 }),
  minutes: fc.integer({ min: 0, max: 59 }),
  months: fc.integer({ min: 0, max: 12 }),
  days: fc.integer({ min: 0, max: 30 }),
  marker: fc.boolean(),
  key: fc.constantFrom("a", "false", false),
  dots: fc.boolean(),
}), { seed, numRuns: 16 });

export const generated = {};
for (const [index, input] of inputs.entries()) {
  const { hours, minutes, months, days, marker, key, dots } = input;
  generated["partial_" + index] = {
    expected: (hours * 60 + minutes) * 60_000,
    run: ({ date }) => date(0).add(date.duration({ hours, minutes })).valueOf(),
  };
  generated["months_" + index] = {
    expected: (months * 365 + 12 * days) * 7_200_000,
    run: ({ date }) => date.duration({ months, days }).asMilliseconds(),
  };
  generated["marker_" + index] = {
    expected: marker,
    run: ({ date }) => date.isDayjs({ $isDayjsObject: marker }),
  };
  generated["filter_" + index] = {
    expected: "a=b",
    run: ({ qs }) => qs.stringify({ a: "b", false: {} }, {
      filter: key === "a" ? ["a"] : ["a", key], allowDots: dots, encodeDotInKeys: dots,
    }),
  };
}
