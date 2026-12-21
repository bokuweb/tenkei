import assert from "node:assert/strict";
import { test } from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import Old from "queueold";
import Fixed from "queuefixed";
import { burstStarts } from "./history-cases/immutable.mjs";

const options = { interval: 100, intervalCap: 2 };

async function starts(Queue, input, timers) {
  const epoch = 1000;
  timers.enable({ now: epoch, apis: ["Date", "setTimeout", "setInterval"] });
  try {
    const queue = new Queue(options);
    const times = [];
    const jobs = [];
    for (const at of input) {
      timers.tick(epoch + at - Date.now());
      jobs.push(queue.add(async () => { times.push(Date.now() - epoch); }));
      await turn();
    }
    for (let i = 0; i < options.interval && times.length < input.length; i++) timers.tick(1);
    assert.equal(times.length, input.length);
    await Promise.all(jobs);
    await queue.onIdle();
    return times;
  } finally {
    timers.reset();
  }
}

test("p-queue fixed windows, every second arrival and final delay without either runner", async t => {
  let late = 0;
  let lateAt101 = 0;
  let nextTick = 0;
  for (let second = 1; second < 100; second++) {
    for (let delay = 1; delay <= 200; delay++) {
      const last = second + delay;
      const input = [0, second, last];
      const fixed = await starts(Fixed, input, t.mock.timers);
      const old = await starts(Old, input, t.mock.timers);
      if (last === 100) {
        // A zero-delay timer may fire on the next tick. Count these apart.
        assert.deepEqual(old, fixed);
        assert.deepEqual(fixed.slice(0, 2), [0, second]);
        assert.ok(fixed[2] === 100 || fixed[2] === 101);
        if (fixed[2] === 101) nextTick++;
        continue;
      }
      assert.deepEqual(fixed, burstStarts(options, input));
      const delayed = last > 100 && delay < 100;
      assert.deepEqual(old, delayed ? [0, second, second + 100] : fixed);
      if (old[2] > fixed[2]) {
        late++;
        if (last === 101) lateAt101++;
      }
    }
  }
  t.diagnostic(JSON.stringify({ late, lateAt101, nextTick }));
  assert.equal(late, 4851);
  assert.equal(lateAt101, 98);
});
