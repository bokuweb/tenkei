import assert from "node:assert/strict";

const baseline = process.argv.includes("--baseline");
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
let indexDescriptors = 0;
try {
  Object.getOwnPropertyDescriptor = (target, key) => {
    if (target === source && typeof key === "number") indexDescriptors++;
    return descriptor(target, key);
  };
  await execute();
} finally {
  Object.getOwnPropertyDescriptor = descriptor;
}
assert.equal(checks, 2);
assert.equal(source.at(-1).n, source.length - 1);
const intrinsic = typeof Object.prototype.__lookupGetter__ === "function";
assert.equal(indexDescriptors / checks, baseline || !intrinsic ? source.length : 1);
console.log({ baseline, intrinsic, checks, rows: source.length, indexDescriptors });
