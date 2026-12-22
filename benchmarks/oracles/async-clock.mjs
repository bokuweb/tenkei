import assert from "node:assert/strict";

export const clockBudget = Object.freeze({ epoch: 1000, until: 500, maxEvents: 128 });

export function beginClock(vi) {
  const { epoch, until, maxEvents } = clockBudget;
  const events = [];
  const pending = new Map();
  let next = 1;
  vi.useFakeTimers({ now: epoch, toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
  const now = () => Date.now() - epoch;
  function record(kind, id, delay) {
    assert.ok(events.length < maxEvents, "Clock event budget exceeded");
    events.push({ kind, id, at: now(), ...(delay === undefined ? {} : { delay }) });
  }
  assert.equal(now(), 0);
  const saved = { setTimeout, clearTimeout, setInterval, clearInterval };
  for (const type of ["Timeout", "Interval"]) {
    const set = "set" + type;
    const clear = "clear" + type;
    globalThis[set] = (callback, delay = 0, ...args) => {
      const id = next++;
      record(type === "Timeout" ? "set" : "interval", id, delay);
      const handle = saved[set](function (...values) {
        if (type === "Timeout") pending.delete(handle);
        record("fire", id);
        return callback.apply(this, values);
      }, delay, ...args);
      pending.set(handle, id);
      return handle;
    };
    globalThis[clear] = handle => {
      if (pending.has(handle)) {
        record("clear", pending.get(handle));
        pending.delete(handle);
      }
      return saved[clear](handle);
    };
  }
  return {
    now,
    start: id => record("start", id),
    complete: id => record("complete", id),
    async advanceTo(at) {
      assert.ok(Number.isSafeInteger(at) && at >= now() && at < until);
      await vi.advanceTimersByTimeAsync(at - now());
      assert.equal(now(), at);
      record("tick", 0);
    },
    async finish() {
      await vi.advanceTimersByTimeAsync(until - now());
      record("tick", 0);
      assert.equal(now(), until);
      assert.equal(pending.size, 0);
      assert.equal(vi.getTimerCount(), 0);
      return { maxEvents, until, events };
    },
    release() {
      Object.assign(globalThis, saved);
      vi.useRealTimers();
    },
  };
}
