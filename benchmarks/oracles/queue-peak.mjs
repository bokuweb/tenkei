import { setImmediate as turn } from "node:timers/promises";

export async function queuePeak(Queue, history, trigger, requireSecond = false) {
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
    if (history[index++] === trigger && (!requireSecond || history[1] > 0)) nested.push(queue.add(work));
  });
  await Promise.all(history.map(() => queue.add(work)));
  await Promise.all(nested);
  return peak;
}
