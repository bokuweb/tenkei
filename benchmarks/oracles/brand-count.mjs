import assert from "node:assert/strict";
import { types } from "node:util";

const eager = process.argv.includes("--eager-baseline");
const baseline = eager || process.argv.includes("--baseline");
const { oracleProperty, pass } = baseline ? await import("../../npm/dist/baseline/npm/laws.js")
  : await import("../../npm/dist/npm/laws.js");
const source = Array.from({ length: 16383 }, (_, n) => ({ child: { n } }));
const records = new WeakSet(source);
for (const row of source) records.add(row.child);
let execute;
let checks = 0;
oracleProperty({
  id: "snapshot.brands",
  law: { statement: "Readers see the latest child", authority: "snapshot", limits: "one array" },
  histories: [source, source],
  driver(rows) { rows.at(-1).child.n = -1; },
  model: rows => rows.at(-1).child.n,
  check(rows, _, expected) {
    assert.equal(expected, checks < 2 ? source.length - 1 : 42);
    assert.equal(rows.at(-1).child.n, expected);
    if (++checks === 2) {
      source.at(-1).child = { n: 42 };
      records.add(source.at(-1).child);
    }
    return pass;
  },
}, (_, body) => { execute = body; });

const isMap = types.isMap;
const symbols = Object.getOwnPropertySymbols;
let mapChecks = 0;
let symbolChecks = 0;
try {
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
  types.isMap = isMap;
  Object.getOwnPropertySymbols = symbols;
}
assert.equal(checks, 3);
assert.equal(symbolChecks, source.length * 2 * checks);
const fullScans = eager ? 1 : 2;
assert.equal(mapChecks, baseline && !eager ? symbolChecks : source.length * 2 * fullScans + 1);
console.log({ baseline, checks, mapChecks, symbolChecks });
