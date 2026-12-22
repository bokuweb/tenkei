import { test, expect, vi } from "vitest";
import { useOracleClock as upstream } from "@tanstack/oracles";
import { useOracleClock as core } from "../../npm/dist/ts/clock.js";
import { useOracleClock as adapter } from "../../npm/dist/npm/vitest.js";

for (const [name, install, expected] of [
  ["Oracles", upstream, [100, 101, 102]],
  ["Tenkei core", core, [100, 100, 100]],
  ["Tenkei Vitest", adapter, [100, 101, 102]],
]) {
  test(name + " nested zero-delay callbacks", async () => {
    const epoch = 1000;
    const clock = install({ now: epoch, maxTimers: 20 });
    try {
      if (install === upstream) vi.setSystemTime(epoch);
      const times = [];
      function tick() {
        times.push(Date.now() - epoch);
        if (times.length < 3) setTimeout(tick, 0);
      }
      setTimeout(tick, 100);
      if (install === upstream) await vi.advanceTimersByTimeAsync(400);
      else await clock.advanceBy(400);
      expect(times).toEqual(expected);
    } finally {
      clock.release();
    }
  });
}
