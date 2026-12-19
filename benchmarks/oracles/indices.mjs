import assert from "node:assert/strict";

const denseBaseline = process.argv.includes("--dense-baseline");
const baseline = denseBaseline || process.argv.includes("--baseline");
const { oracleProperty, pass } = baseline ? await import("../../npm/dist/baseline/npm/laws.js")
  : await import("../../npm/dist/npm/laws.js");
const source = Array.from({ length: 16383 }, (_, n) => ({ n }));
let execute;
let checks = 0;
oracleProperty({
  id: "snapshot.indices",
  law: { statement: "The model sees the original row", authority: "snapshot", limits: "one history" },
  histories: [source],
  driver(rows) { rows.at(-1).n = -1; },
  model: rows => rows.at(-1).n,
  check(rows, _, expected) {
    assert.equal(expected, source.length - 1);
    assert.equal(rows.at(-1).n, expected);
    checks++;
    return pass;
  },
}, (_, body) => { execute = body; });

const descriptor = Object.getOwnPropertyDescriptor;
const rows = new WeakSet(source);
let indexDescriptors = 0;
let fieldDescriptors = 0;
try {
  Object.getOwnPropertyDescriptor = (target, key) => {
    if (target === source && typeof key === "number") indexDescriptors++;
    if (key === "n" && rows.has(target)) fieldDescriptors++;
    return descriptor(target, key);
  };
  await execute();
} finally {
  Object.getOwnPropertyDescriptor = descriptor;
}
assert.equal(checks, 2);
assert.equal(source.at(-1).n, source.length - 1);
const intrinsic = typeof Object.prototype.__lookupGetter__ === "function";
assert.equal(indexDescriptors / checks, (baseline && !denseBaseline) || !intrinsic ? source.length : 1);
assert.equal(fieldDescriptors / checks, baseline || !intrinsic ? source.length : 0);
console.log({ baseline, intrinsic, checks, rows: source.length, indexDescriptors, fieldDescriptors });
