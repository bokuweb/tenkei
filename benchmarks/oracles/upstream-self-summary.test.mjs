import assert from "node:assert/strict";
import test from "node:test";
import { summarize } from "./upstream-self-summary.mjs";
import prior from "./upstream-results.json" with { type: "json" };
import self from "./upstream-self-results.json" with { type: "json" };

const selected = prior.children.tanstack["tests/oracle-property-self-oracle.test.ts"].selected;
const { revision, seed, collected } = self;
const batch = rows => ({ revision, seed, collected, selected: rows.length, rows });
const first = batch(selected.map(name => ({ name, tanstack: "passed", tenkei: "passed" })));
const rest = batch(self.rows);

test("counts each registration once, ignoring selective retries", () => {
  assert.deepEqual(summarize([rest, first]).outcomes, { both: 572, tanstackOnly: 305, tenkeiOnly: 0, neither: 0 });
});

test("rejects partial, duplicated, substituted, skipped or incompatible results", () => {
  for (const patch of [{ seed: 43 }, { revision: "wrong" }, { selected: 0 },
    { rows: first.rows.slice(1) }, { rows: first.rows.with(0, first.rows[1]) },
    { rows: first.rows.with(0, { ...first.rows[0], name: "unknown" }) },
    { rows: first.rows.with(0, { ...first.rows[0], tenkei: "skipped" }) }]) {
    assert.throws(() => summarize([rest, { ...first, ...patch }]), assert.AssertionError);
  }
  assert.throws(() => summarize([rest]), /inventory/);
});

test("resume accepts a checkpoint only with the missing names supplied exactly once", () => {
  const checkpoint = { ...first, rows: first.rows.slice(0, -1) };
  const last = batch(first.rows.slice(-1));
  assert.deepEqual(summarize([checkpoint, rest, last], true), summarize([first, rest]));
  assert.throws(() => summarize([checkpoint, rest], true), /inventory/);
  assert.throws(() => summarize([checkpoint, rest, last, last], true), /duplicate/);
  assert.throws(() => summarize([checkpoint, rest, last]), /unfinished/);
});

test("saved Vitest comparison covers every registration and preserves upstream passes", async () => {
  const { default: report } = await import("./upstream-self-vitest.json", { with: { type: "json" } });
  assert.deepEqual(summarize([report]), report);
  assert.equal(report.outcomes.both, 877);
});
