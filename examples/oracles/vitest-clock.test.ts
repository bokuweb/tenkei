import { expect, test, vi } from "vitest";
import { useOracleClock } from "tenkei/oracles/vitest";

test("driver advances and Vitest advances share a timer budget", async () => {
  const before = [setTimeout, setInterval, Date];
  const clock = useOracleClock({ maxTimers: 2, now: 123 });
  const fired: number[] = [];
  try {
    setTimeout(() => fired.push(Date.now()), 1);
    setTimeout(() => fired.push(Date.now()), 2);
    setTimeout(() => fired.push(Date.now()), 3);
    await clock.advanceBy(1);
    await vi.advanceTimersByTimeAsync(2);
    expect(fired).toEqual([124, 125]);
  } finally {
    expect(() => clock.release()).toThrow(/bounded clock/);
  }
  expect([setTimeout, setInterval, Date]).toEqual(before);
  expect(vi.isFakeTimers()).toBe(false);
});

test("a periodic timer stops at the limit and the next clock starts clean", async () => {
  const clock = useOracleClock({ maxTimers: 1 });
  let calls = 0;
  try {
    setInterval(() => ++calls, 1);
    await expect(clock.runAll()).rejects.toThrow(/bounded clock/);
    expect(calls).toBe(1);
  } finally {
    expect(() => clock.release()).toThrow(/bounded clock/);
  }
  const next = useOracleClock({ maxTimers: 1 });
  try {
    setTimeout(() => ++calls, 1);
    await next.runAll();
    expect(calls).toBe(2);
  } finally {
    next.release();
  }
});

test("a large pending queue reports the clock limit before Vitest's loop guard", async () => {
  const clock = useOracleClock({ maxTimers: 1 });
  let calls = 0;
  try {
    for (let i = 0; i < 8; i++) setTimeout(() => ++calls, i);
    await expect(clock.runAll()).rejects.toMatchObject({ name: "OracleClockLimitError", maxTimers: 1 });
    expect(calls).toBe(1);
  } finally {
    expect(() => clock.release()).toThrow(/bounded clock/);
  }
});
