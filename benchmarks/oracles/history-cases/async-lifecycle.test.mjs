import Old from "queueold";
import Fixed from "queuefixed";
import { registerAsync } from "../async-property.mjs";

const Queue = process.env.VERSION === "before" ? Old : Fixed;
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const id = process.env.ORACLE_PROPERTY;
const rules = {
  reentrant: {
    statement: "Adding a job from the active listener respects concurrency one",
    async run(input, publish, clock) {
      const queue = new Queue({ concurrency: 1 });
      let active = 0;
      const add = i => queue.add(async () => {
        clock.start(i);
        publish("running", ++active);
        await wait(input[i]);
        active--;
      }).then(() => clock.complete(i));
      let nested;
      queue.once("active", () => { nested = add(1); });
      const first = add(0);
      const jobs = [first, nested, ...input.slice(2).map((_, i) => add(i + 2))];
      const schedule = await clock.finish();
      await Promise.all(jobs);
      return schedule;
    },
    judge: (_, values) => values.map(count => count === 1),
  },
  drained: {
    statement: "Notify onSizeLessThan when the last waiting job starts",
    async run(input, publish, clock) {
      const queue = new Queue({ autoStart: false });
      let notified = false;
      const jobs = input.map((duration, i) => queue.add(async () => {
        clock.start(i);
        await wait(duration);
        publish("notified", notified);
      }).then(() => clock.complete(i)));
      const signal = queue.onSizeLessThan(1).then(() => { notified = true; });
      queue.start();
      const schedule = await clock.finish();
      await Promise.all([...jobs, signal]);
      return schedule;
    },
    judge: (_, values) => values.map(value => value === true),
  },
  aborted: {
    statement: "Abort inside a job rejects the returned promise with the abort reason",
    async run(input, publish, clock) {
      const queue = new Queue({ concurrency: 1 });
      const jobs = input.map((duration, i) => {
        const controller = new AbortController();
        const reason = new Error("cancelled");
        return queue.add(() => {
          clock.start(i);
          controller.abort(reason);
          return wait(duration);
        }, { signal: controller.signal }).then(() => false, error => {
          if (error !== reason) throw error;
          return true;
        }).then(cancelled => {
          clock.complete(i);
          publish("cancelled", cancelled);
        });
      });
      const schedule = await clock.finish();
      await Promise.all(jobs);
      return schedule;
    },
    judge: (_, values) => values.map(value => value === true),
  },
};
registerAsync({
  id, ...rules[id], authority: "p-queue concurrency, size notifications and AbortSignal",
  limits: "One queue and up to three jobs with positive durations",
});
