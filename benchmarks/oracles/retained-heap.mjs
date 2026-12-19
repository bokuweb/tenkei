import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";

async function sample(engine) {
  const { oracleProperty, pass } = engine === "baseline"
    ? await import("../../npm/dist/baseline/npm/laws.js")
    : await import("../../npm/dist/npm/laws.js");
  const make = offset => Array.from({ length: 16383 }, (_, n) => ({ child: { n: n + offset } }));
  const a = make(0);
  const b = make(1);
  const heap = [];
  const values = [];
  let execute;
  oracleProperty({
    id: "snapshot.heap",
    law: { statement: "The current input is isolated", authority: "snapshot", limits: "two arrays" },
    histories: [a, b, a, a, a],
    driver(rows) {
      global.gc();
      heap.push(process.memoryUsage().heapUsed);
      rows[0].child.n = -1;
    },
    model: rows => rows[0].child.n,
    check(rows, _, expected) {
      assert.equal(rows[0].child.n, expected);
      values.push(expected);
      return pass;
    },
  }, (_, body) => { execute = body; });
  await execute();
  assert.deepEqual(values, [0, 0, 1, 0, 0, 0]);
  assert.equal(heap.length, values.length);
  return heap;
}

const arg = process.argv[2];
if (arg === "baseline" || arg === "tenkei") {
  console.log(JSON.stringify(await sample(arg)));
} else {
  const pairs = [];
  for (let i = 0; i < 6; i++) {
    const pair = {};
    for (const engine of i % 2 ? ["tenkei", "baseline"] : ["baseline", "tenkei"]) {
      pair[engine] = JSON.parse(execFileSync(process.execPath,
        ["--expose-gc", import.meta.filename, engine], { encoding: "utf8" }));
    }
    pairs.push(pair);
  }
  const stages = ["first A", "repeat A", "switch B", "return A", "repeat A again", "third A"];
  for (const [i, stage] of stages.entries()) {
    const bytes = pairs.map(p => p.baseline[i] - p.tenkei[i]).sort((a, b) => a - b);
    console.log(stage, "bytes saved (median min max)", (bytes[2] + bytes[3]) / 2, bytes[0], bytes[5]);
  }
  if (arg) writeFileSync(arg, JSON.stringify({ node: process.version, stages, pairs }, null, 2) + "\n");
}
