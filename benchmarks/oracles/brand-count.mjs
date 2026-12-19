import assert from "node:assert/strict";
import { replacementCount } from "./replacement-count.mjs";
import { parseArgs, types } from "node:util";

const { values } = parseArgs({
  options: {
    release: { type: "boolean" }, share: { type: "boolean" }, swap: { type: "boolean" }, baseline: { type: "boolean" }, "eager-baseline": { type: "boolean" },
    "deferred-baseline": { type: "boolean" }, "restart-baseline": { type: "boolean" },
    "single-baseline": { type: "boolean" }, "replace-count": { type: "string" },
  },
});
const { swap, share, release } = values;
const reuse = swap || share || release;
if (reuse && Object.keys(values).length !== (values.baseline ? 2 : 1)) {
  throw new Error("Use --swap, --share or --release with optional --baseline");
}
const replacements = reuse ? 0 : replacementCount(values) || 1;
const eager = values["eager-baseline"];
const deferred = values["deferred-baseline"];
const restart = values["restart-baseline"];
const single = values["single-baseline"];
const baseline = !!(eager || deferred || restart || single || values.baseline);
if (baseline && !single && replacements > 1) throw new Error("Multiple replacements require --single-baseline or the current build");
const { oracleProperty, pass } = baseline ? await import("../../npm/dist/baseline/npm/laws.js")
  : await import("../../npm/dist/npm/laws.js");
const stableRuns = baseline && !reuse && !deferred && !restart && !single ? 2 : 3;
const source = Array.from({ length: 16383 }, (_, n) => ({ child: { n } }));
const original = source.at(-1).child;
const records = new WeakSet(source);
for (const row of source) records.add(row.child);
let execute;
let checks = 0;
oracleProperty({
  id: "snapshot.brands",
  law: { statement: "Readers see the latest child", authority: "snapshot", limits: "one array" },
  histories: Array(release ? stableRuns + 1 : stableRuns).fill(source),
  driver(rows) { rows.at(-1).child.n = -1; },
  model: rows => rows.at(-1).child.n,
  check(rows, _, expected) {
    assert.equal(expected, checks === stableRuns ? (reuse ? source.length - 2 : 42) : source.length - 1);
    assert.equal(rows.at(-1).child.n, expected);
    if (++checks === stableRuns) {
      if (share || release) {
        source.at(-1).child = source.at(-2).child;
      } else if (swap) {
        const [a, b] = source.slice(-2);
        [a.child, b.child] = [b.child, a.child];
      } else {
        for (const row of source.slice(-replacements)) {
          row.child = { n: 42 };
          records.add(row.child);
        }
      }
    }
    if (release && checks === stableRuns + 1) source.at(-1).child = original;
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
assert.equal(checks, stableRuns + (release ? 2 : 1));
const count = source.length * 2;
if (release) {
  assert.equal(writes, count * (baseline ? 4 : 3) - 1);
  assert.equal(symbolChecks, count * checks - 1);
  assert.equal(mapChecks, count * 2 + 1);
} else if (share) {
  assert.equal(writes, count * 3 - 1);
  assert.equal(symbolChecks, count * checks - 1 + (baseline ? count - 1 : 0));
  assert.equal(mapChecks, baseline ? writes : count * 2);
} else if (swap) {
  assert.equal(writes, count * (baseline ? 3 : 2));
  assert.equal(symbolChecks, count * checks + (baseline ? count - 3 : 0));
  assert.equal(mapChecks, writes + (baseline ? 0 : 1));
} else {
  const secondMismatch = single && replacements > 1;
  const indexed = restart || secondMismatch ? 3 : baseline && !single ? checks : 2;
  const repeated = restart ? count - 1 : secondMismatch ? count - 2 * replacements + 3 : 0;
  assert.equal(writes, count * indexed);
  assert.equal(symbolChecks, count * checks + repeated);
  if (secondMismatch) assert.equal(mapChecks, writes + 1);
  else if (eager || deferred || single || !baseline) assert.equal(mapChecks, count * (eager ? 1 : 2) + replacements);
  else assert.equal(mapChecks, writes);
}
console.log({ baseline, ...values, checks, replacements, mapChecks, symbolChecks, writes });
