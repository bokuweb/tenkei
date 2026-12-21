import assert from "node:assert/strict";
import { test } from "node:test";
import { oracleProperty, pass } from "../../npm/dist/npm/oracles.js";

for (const stage of ["clean run", "corruption", "mutant judgment", "mutant run"]) {
  test("bound calibration preserves the selected history and cause of a failed " + stage, async () => {
    const cause = new Error("bad shipment");
    const history = { enumerated: 1 };
    const id = "stock." + stage.replace(" ", "-");
    let run;
    oracleProperty({
      id,
      law: { statement: "Count arrivals", authority: "warehouse", limits: "two batches" },
      histories: [1, 2],
      model: n => n,
      driver(n, observe) {
        if (stage === "clean run") throw cause;
        observe("arrived", n);
      },
      check(_, trace, expected) {
        if (trace[0].value !== expected) throw cause;
        return pass;
      },
      calibrations: [{
        name: "lost shipment", history, law: id,
        ...stage === "mutant run" ? { driver(_, observe) { observe("arrived", 0); } } : {
          corrupt() {
            if (stage === "corruption") throw cause;
            return [{ checkpoint: "arrived", value: 0 }];
          }
        }
      }]
    }, { register(_, __, execute) { run = execute; } });
    await assert.rejects(run({
      select: { kind: "calibration", index: 0, history, label: "two boxes" },
      signal: new AbortController().signal,
    }), error => {
      assert.equal(error.message, id + ': calibration "lost shipment" on enumerated history: two boxes: selected ' + stage + ' failed: bad shipment');
      assert.equal(error.cause, cause);
      return true;
    });
  });
}

test("a driver failure only yields to a violation at a recorded checkpoint during calibration search", async () => {
  const cause = new Error("shipment interrupted");
  let run;
  oracleProperty({
    id: "stock.partial",
    law: { statement: "Count arrivals", authority: "warehouse", limits: "one batch" },
    histories: [1],
    model: n => n,
    driver(n, observe) { observe("arrived", n); },
    check(_, trace, expected) {
      return trace[0].value === expected ? pass :
        { kind: "violation", checkpoint: "arrived", difference: "lost shipment", law: "stock.partial" };
    },
    calibrations: ["arrived", "sent"].map(name => ({
      name, law: "stock.partial",
      driver(_, observe) { observe(name, 0); throw cause; }
    }))
  }, { register(_, __, execute) { run = execute; } });
  const search = index => run({ select: { kind: "calibration", index }, signal: new AbortController().signal });
  await assert.rejects(search(1), error => error === cause);
  await search(0);
});

test("an enumerated driver cannot change model inputs or erase a rejected observation", async () => {
  class Fault extends Error {}
  const fault = Object.assign(new Fault("bad batch"), { code: 7 });
  const input = { count: 1, fault, alias: fault };
  for (const invalid of [false, true]) {
    let run;
    oracleProperty({
      id: invalid ? "stock.invalid" : "stock.changed",
      law: { statement: "Keep count", authority: "warehouse", limits: "one batch" },
      histories: [input],
      model: plan => plan.count,
      driver(plan, observe) {
        assert.ok(plan.fault instanceof Fault);
        assert.equal(plan.fault, plan.alias);
        assert.equal(plan.fault.code, 7);
        if (invalid) {
          try { observe("bad", () => {}); } catch {}
        } else plan.count = 0;
        observe("count", plan.count);
      },
      check(_, trace, count) {
        return trace[0].value === count ? pass :
          { kind: "violation", checkpoint: "count", difference: "changed count", law: "stock.changed" };
      }
    }, { register(_, __, execute) { run = execute; } });
    await assert.rejects(run({
      select: { kind: "case", index: 0, entries: new Map() },
      signal: new AbortController().signal, stringify: JSON.stringify, command: () => "rerun"
    }), invalid ? /observation 0 .*bad/ : /changed count/);
    assert.equal(input.count, 1);
  }
});
