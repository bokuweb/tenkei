import { expect, test, vi } from "vitest";
import { useOracleClock } from "@tanstack/oracles";
import { withOracleClock, windowBoundarySchedule, OracleClockDeadlineError } from "../../npm/dist/ts/clock.js";
import Old from "queueold";
import Fixed from "queuefixed";

const epoch = 1000;
const interval = 100;
const deadline = interval + 1;

// Same three immediate jobs, with an independent trace of actual starts.
async function submit(Queue, starts, input) {
  const queue = new Queue({ interval, intervalCap: 2 });
  await Promise.all(input.map(at =>
    new Promise(resolve => setTimeout(resolve, at))
      .then(() => queue.add(async () => { starts.push(Date.now() - epoch); }))));
  return starts.length;
}

test("all 99 second arrivals agree with an explicit start-time check", async () => {
  for (const Queue of [Old, Fixed]) {
    let late = 0;
    for (let second = 1; second < interval; second++) {
      const input = Object.freeze(windowBoundarySchedule(interval, [0, second]));
      const actual = [];
      const clock = useOracleClock({ maxTimers: 20 });
      try {
        vi.setSystemTime(epoch);
        const jobs = submit(Queue, actual, input);
        await vi.advanceTimersByTimeAsync(200);
        expect(await jobs).toBe(3);
      } finally {
        clock.release();
      }
      const missed = actual[2] > deadline;
      expect(actual).toEqual([0, second, Queue === Old ? second + interval : deadline]);
      const options = { now: epoch, maxTimers: 20, maxIdleTurns: 5 };
      const unbounded = [];
      expect(await withOracleClock(() => submit(Queue, unbounded, input), options)).toBe(3);
      expect(unbounded).toEqual(actual);
      const bounded = [];
      const result = withOracleClock(() => submit(Queue, bounded, input), {
        ...options, maxElapsedMs: deadline,
      });
      if (missed) {
        late++;
        await expect(result).rejects.toBeInstanceOf(OracleClockDeadlineError);
        expect(bounded).toEqual([0, second]);
      } else {
        await expect(result).resolves.toBe(3);
        expect(bounded).toEqual(actual);
      }
    }
    expect(late).toBe(Queue === Old ? 98 : 0);
  }
}, 30000);
