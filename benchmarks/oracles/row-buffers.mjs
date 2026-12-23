import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";

const size = 16383;

async function sample(engine, pairs) {
  const folder = engine === "baseline" ? "baseline/" : "";
  const { oracleProperty, pass } = await import("../../npm/dist/" + folder + "npm/laws.js");
  const input = Array.from({ length: size }, () => ({ n: 0 }));
  const bytes = [];
  let execute;
  oracleProperty({
    id: "snapshot.buffers",
    law: { statement: "Each pair shares writes within a reader", authority: "input", limits: String(pairs) },
    histories: Array(7).fill(input),
    driver(rows) {
      global.gc();
      bytes.push(process.memoryUsage().arrayBuffers);
      rows.at(-4).n = 1;
      rows.at(-3).n = 2;
      assert.equal(rows.at(-1).n, bytes.length > 2 && pairs >= 1 ? 1 : 0);
      assert.equal(rows.at(-2).n, bytes.length > 2 && pairs === 2 ? 2 : 0);
    },
    model: rows => rows.at(-1).n,
    check(rows, _, expected) {
      assert.equal(expected, 0);
      assert.equal(rows.at(-2).n, 0);
      if (bytes.length === 2) {
        if (pairs >= 1) input[size - 1] = input[size - 4];
        if (pairs === 2) input[size - 2] = input[size - 3];
      }
      return pass;
    },
  }, (_, body) => { execute = body; });
  await execute();
  assert.equal(bytes.length, 8);
  return bytes;
}

const [output, engine, pairs] = process.argv.slice(2);
if (output === "--sample") {
  console.log(JSON.stringify(await sample(engine, Number(pairs))));
} else {
  const results = [];
  for (const pairs of [0, 1, 2]) {
    for (const engine of ["baseline", "tenkei"]) {
      const bytes = JSON.parse(execFileSync(process.execPath,
        ["--expose-gc", import.meta.filename, "--sample", engine, String(pairs)]));
      results.push({ engine, pairs, bytes, deltas: bytes.slice(2).map(n => n - bytes[1]) });
    }
  }
  writeFileSync(output, JSON.stringify({ node: process.version, size, results }, null, 2) + "\n");
}
