import assert from "node:assert/strict";

const [engine, count] = process.argv.slice(2);
assert.ok(["baseline", "tenkei"].includes(engine));
const size = Number(count);
assert.ok(Number.isSafeInteger(size) && size >= 4);
const folder = engine === "tenkei" ? "" : "baseline/";
const { oracleProperty, pass } = await import("../../npm/dist/" + folder + "npm/laws.js");
const input = Array.from({ length: size }, (_, amount) => ({ amount, unit: "months" }));
let execute;
let checks = 0;
oracleProperty({
  id: "snapshot.flat",
  law: { statement: "Readers see independent rows", authority: "input", limits: "Four tail replacements" },
  histories: Array(11).fill(input),
  driver(rows) {
    rows[0].amount = -1;
  },
  model: rows => rows[0].amount,
  check(rows, _, expected) {
    assert.equal(expected, 0);
    assert.equal(rows[0].amount, 0);
    assert.equal(rows.at(-1).amount, size - 1);
    for (let i = size - 4; i < size; i++) input[i] = { ...input[i] };
    checks++;
    return pass;
  },
}, (_, body) => { execute = body; });

const start = process.threadCpuUsage();
await execute();
const { user, system } = process.threadCpuUsage(start);
assert.equal(checks, 12);
assert.equal(input[0].amount, 0);
console.log((user + system) / 1000);
