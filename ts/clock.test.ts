import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { pathToFileURL } from "node:url";
import { createCampaign } from "./campaign.ts";
import type { CampaignBindings } from "./campaign.ts";
import { setImmediate as nextImmediate } from "node:timers/promises";
import { useOracleClock, windowBoundarySchedule, OracleClockDeadlineError, OracleQueueTimeoutError, OracleClockIdleError, OracleClockLimitError, withOracleClock, withinTurns, waitForIdle, settleQueue } from "./clock.ts";

const realTimers = [Date, setTimeout, clearTimeout, setInterval, clearInterval] as const;

function assertTimersRestored() {
  assert.deepEqual([Date, setTimeout, clearTimeout, setInterval, clearInterval], realTimers);
}

test("advances virtual Date, runs microtasks between callbacks and discards unused timers", async () => {
  const observed: Array<[string, number]> = [];
  await withOracleClock(async () => {
    assert.equal(new Date().getTime(), 100);
    assert.equal(Date(), new realTimers[0](100).toString());
    const far = setTimeout(() => observed.push(["cancelled", Date.now()]), 8000);
    clearTimeout(far);
    setTimeout((label: string) => {
      observed.push([label, Date.now()]);
      queueMicrotask(() => observed.push(["microtask", Date.now()]));
    }, 0, "zero");
    await new Promise<void>((done) => {
      setTimeout(() => {
        observed.push(["default", Date.now()]);
        setTimeout(() => {
          observed.push(["nested", Date.now()]);
          done();
        }, 20);
      });
    });
    setTimeout(() => observed.push(["outside the body", Date.now()]), 40);
  }, { now: 100 });

  assert.deepEqual(observed, [["zero", 100], ["microtask", 100], ["default", 100], ["nested", 120]]);
  assertTimersRestored();
});

test("real idle work can schedule a later virtual callback", async () => {
  const [, hostTimeout] = realTimers;
  const value = await withOracleClock(async () => {
    await new Promise<void>((done) => { hostTimeout(done, 15); });
    return new Promise<number>((done) => { setTimeout(() => done(Date.now()), 5000); });
  }, { now: 10 });
  assert.equal(value, 5010);
  assertTimersRestored();
});

test("a repeating timer fails after exactly the selected number of callbacks", async () => {
  const observed: number[] = [];
  await assert.rejects(withOracleClock(() => new Promise(() => {
    setInterval(() => observed.push(Date.now()), 2);
  }), { maxTimers: 3 }), (error) => {
    assert.ok(error instanceof OracleClockLimitError);
    assert.equal(error.law, "bounded clock");
    assert.equal(error.checkpoint, "clock");
    assert.equal(error.maxTimers, 3);
    return true;
  });
  assert.deepEqual(observed, [2, 4, 6]);
  assertTimersRestored();
  assert.equal(await withOracleClock(() => 17, { maxTimers: 0 }), 17);
  assertTimersRestored();
});

test("rejects overlapping scopes and restores ambient APIs after rejected work", async () => {
  const failure = new Error("driver rejected");
  let open!: () => void;
  const outer = withOracleClock(async () => {
    await new Promise<void>((done) => { open = done; });
    throw failure;
  }, { now: 43 });
  await assert.rejects(withOracleClock(() => 0), /clock scope is already active/);
  assert.equal(Date.now(), 43);
  open();
  await assert.rejects(outer, (error) => error === failure);
  assertTimersRestored();
  assert.equal(await withOracleClock(() => Date.now()), 0);
});

test("failed promise-based timer callbacks retain their own error and restore ambient APIs", async () => {
  const failure = new Error("timer rejected");
  await assert.rejects(withOracleClock(() => new Promise(() => {
    setTimeout(async () => {
      await new Promise<void>((done) => { setTimeout(done, 30); });
      throw failure;
    }, 0);
  })), (error) => error === failure);
  assertTimersRestored();
});

test("an opt-in host-turn bound stops idle work even when it schedules no timers", async () => {
  await assert.rejects(withOracleClock(() => new Promise(() => {}), { maxIdleTurns: 2 }), (error) => {
    assert.ok(error instanceof OracleClockIdleError);
    assert.equal(error.maxIdleTurns, 2);
    return true;
  });
  assertTimersRestored();
});

test("withinTurns counts real event-loop turns and recognizes rejected promises", async () => {
  assert.equal(await withinTurns(new Promise(() => {}), 2), false);
  assert.equal(await withinTurns(Promise.resolve(1), 0), true);
  assert.equal(await withinTurns(Promise.reject(new Error("rejected")), 0), true);
  assert.equal(await withinTurns(nextImmediate(), 1), true);
  assert.throws(() => withinTurns(Promise.resolve(), -1), RangeError);
});

test("the Wasm campaign observes an ambient timer across separate driver calls", async () => {
  const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
  const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
  await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
  const bindings: CampaignBindings = wasm;
  const campaign = createCampaign(
    bindings,
    () => [
      { step: 0, name: "scheduled", expected: { elapsed: 0, completed: false } },
      { step: 1, name: "completed", expected: { elapsed: 2500, completed: true } },
    ],
    () => {
      const start = Date.now();
      let completed = false;
      let background: Promise<void>;
      return async (command) => {
        if (command === "schedule") {
          background = new Promise<void>((done) => {
            setTimeout(() => {
              completed = true;
              done();
            }, 2500);
          });
        } else {
          await background;
        }
        return { value: { elapsed: Date.now() - start, completed }, reached: [] };
      };
    },
  );
  const result = await withOracleClock(() => campaign.evaluate(
    "host.timer", { id: "background timer", commands: ["schedule", "complete"] },
  ), { now: 19_000, maxTimers: 1 });
  assert.deepEqual(result, { ok: true, value: { reach: {}, violation: null } });
  assertTimersRestored();
});

test("reports rejected timer callbacks from other JavaScript realms", async () => {
  const original = Date;
  const callback: () => Promise<void> = runInNewContext('(async () => { throw new Error("realm callback"); })');
  await assert.rejects(
    withOracleClock(() => new Promise<never>(() => setTimeout(callback, 0)), { maxIdleTurns: 3 }),
    /realm callback/,
  );
  assert.equal(Date, original);
});

test("idle confirmation restarts when work resumes during the extra turn", async () => {
  const states = [true, false, true, true];
  assert.equal(await waitForIdle(() => states.shift()!, 3), 3);
  assert.equal(await waitForIdle(() => true, 1), 1);
  let ready = false;
  setImmediate(() => { ready = true; });
  await assert.rejects(waitForIdle(() => ready, 1), /host turn budget 1/);
  await assert.rejects(waitForIdle(() => false, 2), /host turn budget 2/);
  await assert.rejects(waitForIdle(() => true, 0), RangeError);
  await assert.rejects(waitForIdle(() => { throw new Error("probe failed"); }, 2), /probe failed/);
  await assert.rejects(waitForIdle(() => 1 as unknown as boolean, 2), TypeError);
});

test("a producer can refill an empty queue after the first idle confirmation", async () => {
  let busy = false;
  const submit = async () => {
    await nextImmediate();
    await nextImmediate();
    busy = true;
    setImmediate(() => { busy = false; });
  };
  const producers = [Promise.resolve(), submit()];
  const queueOnly = waitForIdle(() => !busy, 4);
  const tracked = waitForIdle(() => !busy, 4, { producers });
  assert.equal(await queueOnly, 1);
  assert.equal(await tracked, 4);
});

test("producer failure and unfinished producers cannot pass as idle", async () => {
  const error = new Error("submission failed");
  await assert.rejects(waitForIdle(() => true, 2, { producers: [Promise.reject(error)] }),
    cause => cause === error);
  await assert.rejects(waitForIdle(() => true, 2, { producers: [new Promise(() => {})] }),
    /host turn budget 2/);
  await assert.rejects(waitForIdle(() => true, 1, { producers: [nextImmediate()] }),
    /host turn budget 1/);
});

test("a rejected producer does not hide work admitted before its failure", async () => {
  const error = new Error("input failed");
  const events: string[] = [];
  const work = async () => {
    await nextImmediate();
    await nextImmediate();
    events.push("job failed");
  };
  const job = work();
  const first = nextImmediate("accepted");
  const second = Promise.reject(error);
  const idle = () => events.length > 0;
  const report = settleQueue(idle, 3, [first, second]);
  await assert.rejects(waitForIdle(idle, 3, { producers: [first, second] }), e => e === error);
  assert.deepEqual(events, []);
  const result = await report;
  await job;
  assert.deepEqual(result, { turns: 3, producers: [
    { status: "fulfilled", value: "accepted" },
    { status: "rejected", reason: error },
  ] });
});

test("settleQueue shares a single turn budget across submission and drain", async () => {
  assert.deepEqual(await settleQueue(() => true, 1, []), { turns: 1, producers: [] });
  await assert.rejects(settleQueue(() => true, 1, [nextImmediate()]), /host turn budget 1/);
  await assert.rejects(settleQueue(() => true, 2, [Promise.reject("failed"), new Promise(() => {})]),
    /host turn budget 2/);
  await assert.rejects(settleQueue(() => false, 2, [Promise.reject("failed")]), /host turn budget 2/);
});

test("a queue timeout preserves earlier outcomes in submission order after late settlement", async () => {
  const failure = new Error("read");
  let release!: (value: string) => void;
  const late = new Promise<string>(resolve => { release = resolve; });
  const error = await settleQueue(() => true, 2, [late, Promise.reject(failure), Promise.resolve("ok")])
    .catch(reason => reason);
  assert.ok(error instanceof OracleQueueTimeoutError);
  assert.equal(error.maxTurns, 2);
  release("later");
  await nextImmediate();
  assert.deepEqual(error.producers, [
    { status: "pending" }, { status: "rejected", reason: failure }, { status: "fulfilled", value: "ok" },
  ]);
});

test("settleQueue distinguishes a busy queue from a failed idle probe", async () => {
  await assert.rejects(settleQueue(() => false, 2, [Promise.resolve(3)]), error => {
    assert.ok(error instanceof OracleQueueTimeoutError);
    assert.deepEqual(error.producers, [{ status: "fulfilled", value: 3 }]);
    return true;
  });
  const issue = new Error("probe");
  await assert.rejects(settleQueue(() => { throw issue; }, 2, []), error => error === issue);
});

test("fixed window probes preserve the caller's history and reject unsafe times", () => {
  const prefix = Object.freeze([1000, 1099]);
  assert.deepEqual(windowBoundarySchedule(100, prefix), [1000, 1099, 1101]);
  assert.deepEqual(windowBoundarySchedule(100, prefix, -1), [1000, 1099, 1099]);
  assert.deepEqual(windowBoundarySchedule(100, prefix, 0), [1000, 1099, 1100]);
  for (const invalid of [[], [0, -1], [0, 2, 1], [0, 100], [1.5], [Number.MAX_SAFE_INTEGER]]) {
    assert.throws(() => windowBoundarySchedule(100, invalid));
  }
  assert.throws(() => windowBoundarySchedule(0, prefix));
  assert.throws(() => windowBoundarySchedule(100, prefix, NaN));
});

test("the virtual deadline includes ties and stops before a late effect", async () => {
  const seen: number[] = [];
  const run = (delay: number, maxElapsedMs: number) => withOracleClock(() => new Promise<void>(resolve => {
    setTimeout(() => seen.push(Date.now()), delay);
    setTimeout(resolve, delay);
  }), { now: 1000, maxElapsedMs });
  await run(0, 0);
  await run(10, 10);
  await assert.rejects(run(11, 10), OracleClockDeadlineError);
  await assert.rejects(run(0, -1), RangeError);
  assert.deepEqual(seen, [1000, 1010]);
  assertTimersRestored();
});

test("nested timers can move to the next millisecond without moving root timers", async () => {
  for (const nestedZeroDelayMs of [undefined, 0, 1] as const) {
    const clock = useOracleClock({ now: 1000, nestedZeroDelayMs });
    const times: number[] = [];
    try {
      setTimeout(async () => {
        times.push(Date.now());
        await Promise.resolve();
        setTimeout(() => times.push(Date.now()), 0);
      }, 0);
      setTimeout(() => times.push(Date.now()), 0);
      await clock.advanceBy(0);
      assert.deepEqual(times, nestedZeroDelayMs ? [1000, 1000] : [1000, 1000, 1000]);
      setTimeout(() => times.push(Date.now()), 0);
      await clock.advanceBy(0);
      assert.equal(times.length, nestedZeroDelayMs ? 3 : 4);
      await clock.advanceBy(1);
      assert.deepEqual(times, [1000, 1000, 1000, 1000 + (nestedZeroDelayMs ?? 0)]);
    } finally {
      clock.release();
    }
    assertTimersRestored();
  }
});

test("the deadline excludes a deferred nested callback", async () => {
  const seen: number[] = [];
  await assert.rejects(withOracleClock(() => new Promise<void>(resolve => {
    setTimeout(() => {
      seen.push(Date.now());
      setTimeout(() => { seen.push(Date.now()); resolve(); }, 0);
    }, 5);
  }), { nestedZeroDelayMs: 1, maxElapsedMs: 5 }), OracleClockDeadlineError);
  assert.deepEqual(seen, [5]);
  assert.throws(() => useOracleClock({ nestedZeroDelayMs: 2 as 1 }), /nestedZeroDelayMs/);
  assertTimersRestored();
});
