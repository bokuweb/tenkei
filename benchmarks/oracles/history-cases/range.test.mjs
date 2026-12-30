import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll } from "vitest";
import { cases, expectedScans, initial } from "../range-cases.mjs";

const { ENGINE, VERSION, VIEW, ORACLE_PROPERTY: id } = process.env;
const api = ENGINE === "tenkei" ? await import(process.env.LOCAL_API) : await import("@tanstack/oracles");
const record = { calls: 0, checks: 0, differences: [] };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

const { bounds, fixture = "redb-range" } = cases[id];

api.oracleProperty({
  id,
  law: {
    statement: "A redb range returns exactly the visible keys in ascending order",
    authority: "redb 28d63b9 and f3ce110",
    limits: "One complete half-open scan per transaction over ASCII keys",
  },
  histories: { arbitrary: fc.constant({ scenario: id }), runs: 1, fixedSeeds: [] },
  driver(plan, emit) {
    record.calls++;
    assert.equal(plan.scenario, id);
    const binary = fixture + (process.platform === "win32" ? ".exe" : "");
    const result = JSON.parse(execFileSync(
      "../../target/" + fixture + "/" + VERSION + "/debug/" + binary, [plan.scenario], { timeout: 5000 },
    ));
    record.histories = id === "sweep" ? result : [result];
    assert.equal(record.histories.length, bounds.length);
    for (const [i, history] of record.histories.entries()) {
      assert.deepEqual(history.initial, initial);
      const [scan] = history.transactions.find(tx => tx.id === "scan").ranges;
      assert.deepEqual([scan.start, scan.end], bounds[i]);
      emit(String(i), structuredClone(VIEW === "final" ? history.final : scan.rows));
    }
  },
  model: () => expectedScans(id, VIEW),
  check(plan, trace, expected) {
    record.checks++;
    assert.equal(trace.length, expected.length);
    let first;
    for (const [i, { checkpoint, value }] of trace.entries()) {
      assert.equal(checkpoint, String(i));
      const difference = api.differs(checkpoint, plan.scenario, value, expected[i]);
      if (difference) {
        record.differences.push(i);
        first ??= difference;
        record.index ??= i;
      }
    }
    return first ?? api.pass;
  },
});
