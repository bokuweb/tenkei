import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import fc from "fast-check";
import { afterAll } from "vitest";

const { ENGINE, VERSION, ORACLE_PROPERTY: id, VIEW } = process.env;
const api = ENGINE === "tenkei" ? await import(process.env.LOCAL_API) : await import("@tanstack/oracles");
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

function* permutations(items) {
  if (!items.length) yield [];
  for (const item of items) {
    for (const tail of permutations(items.filter(t => t !== item))) yield [item, ...tail];
  }
}

function explains({ initial, final }, order) {
  const state = { ...initial };
  for (const tx of order) {
    if (Object.entries(tx.reads).some(([key, value]) => state[key] !== value)) return false;
    Object.assign(state, tx.writes);
  }
  return isDeepStrictEqual(state, final);
}

api.oracleProperty({
  id,
  law: {
    statement: "Cross-checked writes must admit a consistent snapshot",
    authority: "Fjall #346",
    limits: "Two or three writers and an optional restore, observing value lengths",
  },
  histories: { arbitrary: fc.constant({ scenario: id }), runs: 1, fixedSeeds: [] },
  driver(plan, emit) {
    record.calls++;
    assert.equal(plan.scenario, id);
    record.raw = JSON.parse(execFileSync(
      "../../target/fjall-version/" + VERSION + "/debug/fjall-serial",
      [plan.scenario], { timeout: 5000 },
    ));
    const { history } = record.raw;
    emit(VIEW, VIEW === "final" ? history.final : history);
  },
  model: () => true,
  check(plan, trace, expected) {
    record.checks++;
    assert.equal(trace.length, 1);
    const [{ checkpoint, value }] = trace;
    assert.equal(checkpoint, VIEW);
    assert.deepEqual(value, VIEW === "final" ? record.raw.history.final : record.raw.history);
    if (VIEW === "final") {
      const keys = plan.scenario === "cycle" ? ["x", "y", "z"] : ["x", "y"];
      record.valid = keys.every(key => value[key] === value["mirror" + key.toUpperCase()]) &&
        (plan.scenario === "independent" || keys.some(key => value[key] !== 2));
    } else {
      record.orders = [...permutations(value.transactions)]
        .filter(order => explains(value, order)).map(order => order.map(tx => tx.id));
      record.valid = record.orders.length > 0;
    }
    const difference = api.differs(checkpoint, id, record.valid, expected);
    if (difference) record.index = 0;
    return difference ?? api.pass;
  },
});
