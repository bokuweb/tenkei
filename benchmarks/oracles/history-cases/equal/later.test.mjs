import { AsyncLocalStorage } from "node:async_hooks";
import Old from "queuefixed";
import Fixed from "p-queue";
import { registerAsync } from "../../async-property.mjs";

const Queue = process.env.VERSION === "before" ? Old : Fixed;
const id = process.env.ORACLE_PROPERTY;
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));

const rules = {
  context: {
    statement: "A paused job starts in the async context of add",
    submit(input, publish, clock) {
      const storage = new AsyncLocalStorage();
      const queue = new Queue({ autoStart: false, concurrency: 1 });
      const jobs = input.map((duration, i) => storage.run(i, () => queue.add(() => {
        clock.start(i);
        publish("label", storage.getStore());
        return wait(duration);
      })));
      storage.run(-1, () => queue.start());
      return jobs;
    },
    judge: (_, labels) => labels.map((label, i) => label === i),
  },
  empty: {
    statement: "onEmpty resolves when the last waiting job starts",
    submit(input, publish, clock) {
      const queue = new Queue({ concurrency: 1 });
      let empty = false;
      const jobs = input.map((duration, i) => queue.add(async () => {
        clock.start(i);
        await wait(duration);
        publish("empty", empty);
      }));
      queue.onEmpty().then(() => { empty = true; });
      return jobs;
    },
    judge: (input, values) => values.map((empty, i) => empty === (i === input.length - 1)),
  },
  saturated: {
    statement: "A busy queue with waiting work stays saturated after lowering concurrency to one",
    submit(input, publish, clock) {
      const queue = new Queue({ concurrency: 2 });
      const jobs = input.map((duration, i) => queue.add(async () => {
        clock.start(i);
        await wait(duration);
        publish("state", [queue.size, queue.isSaturated]);
      }));
      queue.concurrency = 1;
      return jobs;
    },
    judge: (_, values) => values.map(([waiting, saturated]) => saturated === (waiting > 0)),
  },
  "event-order": {
    statement: "The active event precedes error even if a task throws synchronously",
    submit(input, publish, clock) {
      return input.map((duration, i) => {
        const queue = new Queue();
        const events = [];
        for (const name of ["active", "error"]) {
          const observe = () => events.push(name);
          if (queue.addEventListener) queue.addEventListener(name, observe);
          else queue.on(name, observe);
        }
        const reason = new Error("job");
        return queue.add(() => {
          clock.start(i);
          if (!duration) throw reason;
          return wait(duration).then(() => { throw reason; });
        }).catch(error => {
          if (error !== reason) throw error;
          publish("events", events.slice());
        });
      });
    },
    judge: (_, values) => values.map(events => events.length === 2 && events[0] === "active" && events[1] === "error"),
  },
};

const rule = rules[id];
registerAsync({
  id, statement: rule.statement, authority: "p-queue 10.0.0 behavior and upstream fixes",
  limits: "At most three jobs. Zero duration denotes a synchronous throw.",
  async run(input, publish, clock) {
    const jobs = rule.submit(input, publish, clock).map((job, i) => job.then(() => clock.complete(i)));
    const schedule = await clock.finish();
    await Promise.all(jobs);
    return schedule;
  },
  judge: rule.judge,
});
