import assert from "node:assert/strict";
import { test } from "node:test";
const { oracleProperty, pass, differs } = await import(process.env.LOCAL_CORE ?? "../../npm/dist/npm/oracle-core.js");

test("a model and a calibration each receive the original job error", async () => {
  class JobError extends Error {}
  function code({ value }) {
    assert.ok(value.error instanceof JobError);
    assert.equal(value.error, value.pending.get(1));
    assert.equal(value.error.cause.job, 1);
    assert.equal(Object.getOwnPropertyDescriptor(value.error, "cause").enumerable, false);
    return value.error.code;
  }
  const id = "queue.cancel";
  let run;
  oracleProperty({
    id,
    law: { statement: "Preserve cancellation", authority: "queue", limits: "one job" },
    histories: [1],
    driver(_, observe) {
      const error = Object.assign(new JobError("Cancelled", { cause: { job: 1 } }), { code: "CANCELLED" });
      observe("failure", { error, pending: new Map([[1, error]]) });
      error.code = "LATE";
      error.cause.job = 2;
    },
    model(_, [entry]) {
      assert.equal(code(entry), "CANCELLED");
      entry.value.error.code = "MODEL";
      return "CANCELLED";
    },
    check(_, [entry], expected) {
      return differs("failure", id, code(entry), expected) ?? pass;
    },
    calibrations: [{
      name: "timeout", law: id, history: { enumerated: 0 },
      corrupt(trace) {
        assert.equal(code(trace[0]), "CANCELLED");
        trace[0].value.error.code = "ETIMEDOUT";
        return trace;
      },
    }],
  }, { register(_, __, execute) { run = execute; } });
  await run({
    signal: new AbortController().signal,
    select: { kind: "calibration", index: 0, history: { enumerated: 0 }, label: "one job" },
  });
});

test("unsupported job data is rejected without reading accessors", async () => {
  let reads = 0;
  const values = [new Array(2), new Date(0), { get code() { reads++; return "TIMEOUT"; } }];
  for (const [index, value] of values.entries()) {
    let run;
    oracleProperty({
      id: "queue.invalid" + index,
      law: { statement: "Validate job data", authority: "queue", limits: "one job" },
      histories: [1],
      driver(_, observe) { observe("job", value); },
      model: () => true,
      check: () => pass,
    }, { register(_, __, execute) { run = execute; } });
    await assert.rejects(run({
      signal: new AbortController().signal,
      select: { kind: "case", index: 0, entries: new Map() },
      stringify: JSON.stringify, command: () => "rerun",
    }), /observation 0 .*job.*is not observation data/);
  }
  assert.equal(reads, 0);
});
