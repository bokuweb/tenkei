import Earlier from "queueold";
import Old from "queuefixed";
import Fixed from "p-queue";
import { registerAsync } from "../../async-property.mjs";
import { reset } from "../../async-queue.mjs";

const id = process.env.ORACLE_PROPERTY;
const checkReset = id === reset.id;
const [before, after] = checkReset ? [Earlier, Old] : [Old, Fixed];
const Queue = process.env.VERSION === "before" ? before : after;
const intervalCap = checkReset ? 2 : 1;
const interval = 100;
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));

registerAsync({
  id,
  statement: checkReset ? "Start eligible jobs immediately after a fixed window resets"
    : "Start at most one job per fixed 100 ms window",
  authority: "p-queue intervalCap, fixed window mode",
  limits: "Three or four jobs with positive durations and the first arrival at time zero",
  async run(input, publish, clock) {
    const queue = new Queue({ intervalCap, interval });
    const jobs = input.map(async ([arrival, duration], i) => {
      await wait(arrival);
      await queue.add(() => {
        clock.start(i);
        publish("start", clock.now());
        return wait(duration);
      });
      clock.complete(i);
    });
    const schedule = await clock.finish();
    await Promise.all(jobs);
    await queue.onIdle();
    return schedule;
  },
  judge(input, starts) {
    if (checkReset) return starts.map((at, i) => at === input[i][0]);
    const windows = new Set();
    return starts.map(at => {
      const window = Math.floor(at / interval);
      const allowed = !windows.has(window);
      windows.add(window);
      return allowed;
    });
  },
});
