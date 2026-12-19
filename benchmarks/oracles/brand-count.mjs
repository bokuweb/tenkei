import assert from "node:assert/strict";
import { types } from "node:util";

const eager = process.argv.includes("--eager-baseline");
const deferred = process.argv.includes("--deferred-baseline");
const restart = process.argv.includes("--restart-baseline");
const baseline = eager || deferred || restart || process.argv.includes("--baseline");
const { oracleProperty, pass } = baseline ? await import("../../npm/dist/baseline/npm/laws.js")
  : await import("../../npm/dist/npm/laws.js");
const stableRuns = baseline && !deferred && !restart ? 2 : 3;
const source = Array.from({ length: 16383 }, (_, n) => ({ child: { n } }));
const records = new WeakSet(source);
for (const row of source) records.add(row.child);
let execute;
let checks = 0;
oracleProperty({
  id: "snapshot.brands",
  law: { statement: "Readers see the latest child", authority: "snapshot", limits: "one array" },
  histories: Array(stableRuns).fill(source),
  driver(rows) { rows.at(-1).child.n = -1; },
  model: rows => rows.at(-1).child.n,
  check(rows, _, expected) {
    assert.equal(expected, checks < stableRuns ? source.length - 1 : 42);
    assert.equal(rows.at(-1).child.n, expected);
    if (++checks === stableRuns) {
      source.at(-1).child = { n: 42 };
      records.add(source.at(-1).child);
    }
    return pass;
  },
}, (_, body) => { execute = body; });

const isMap = types.isMap;
const symbols = Object.getOwnPropertySymbols;
const set = Map.prototype.set;
let writes = 0;
let mapChecks = 0;
let symbolChecks = 0;
try {
  Map.prototype.set = function (key, value) {
    if (records.has(key)) writes++;
    return set.call(this, key, value);
  };
  types.isMap = value => {
    if (records.has(value)) mapChecks++;
    return isMap(value);
  };
  Object.getOwnPropertySymbols = value => {
    if (records.has(value)) symbolChecks++;
    return symbols(value);
  };
  await execute();
} finally {
  Map.prototype.set = set;
  types.isMap = isMap;
  Object.getOwnPropertySymbols = symbols;
}
assert.equal(checks, stableRuns + 1);
const count = source.length * 2;
const indexed = restart ? 3 : baseline ? checks : 2;
assert.equal(writes, count * indexed);
assert.equal(symbolChecks, count * checks + (restart ? count - 1 : 0));
if (eager || deferred || !baseline) assert.equal(mapChecks, count * (eager ? 1 : 2) + 1);
else assert.equal(mapChecks, writes);
console.log({ baseline, checks, mapChecks, symbolChecks, writes });
