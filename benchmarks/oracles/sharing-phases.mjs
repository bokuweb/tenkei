import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

const phases = ["shared", "released", "separate"];
const cycles = 6;
const samples = cycles * phases.length;

async function measure(engine, size, offset, persistent) {
  assert.ok(["tenkei", "baseline"].includes(engine));
  const { oracleProperty, pass } = engine === "baseline"
    ? await import("../../npm/dist/baseline/npm/laws.js")
    : await import("../../npm/dist/npm/laws.js");
  const at = size - 1 - offset;
  const source = Array.from({ length: size }, () => ({ item: { n: 1 } }));
  const original = source[at].item;
  const times = { shared: [], released: [], separate: [] };
  let checks = 0;
  let start;
  let execute;
  oracleProperty({
    id: "snapshot.phases",
    law: { statement: "Only the linked child sees the write", authority: "snapshot", limits: String(size) },
    histories: Array(samples + 1).fill(source),
    driver(rows) { rows[at - 1].item.n = -1; },
    model: rows => rows[at].item.n,
    check(rows, _, expected) {
      if (checks >= 2) {
        const { user, system } = process.threadCpuUsage(start);
        const phase = persistent ? "shared" : phases[(checks - 2) % 3];
        times[phase].push((user + system) / 1000);
        assert.equal(expected, 1);
        rows[at - 1].item.n++;
        assert.equal(rows[at].item.n, phase === "shared" ? 2 : 1);
        assert.equal(source[at].item.n, 1);
      }
      checks++;
      if (checks >= 2) {
        source[at].item = persistent || checks % 3 === 2 ? source[at - 1].item : original;
        start = process.threadCpuUsage();
      }
      return pass;
    },
  }, (_, body) => { execute = body; });
  await execute();
  assert.equal(checks, samples + 2);
  assert.deepEqual(phases.map(p => times[p].length), persistent ? [samples, 0, 0] : [cycles, cycles, cycles]);
  return times;
}

function median(values) {
  const sorted = values.toSorted((a, b) => a - b);
  const mid = sorted.length / 2;
  return (sorted[mid - 1] + sorted[mid]) / 2;
}

function compare(size, offset, mode) {
  const results = [];
  const engines = ["baseline", "tenkei"];
  for (let round = 0; round < 6; round++) {
    for (const engine of engines) {
      const raw = execFileSync(process.execPath, [import.meta.filename, "--sample", engine, String(size), String(offset), mode]);
      results.push({ size, offset, mode, round, engine, ...JSON.parse(raw) });
    }
    engines.reverse();
  }
  for (const phase of phases) {
    if (!results[0][phase].length) continue;
    for (const engine of engines) {
      const times = results.filter(row => row.engine === engine).map(row => median(row[phase]));
      console.log(size, offset, mode, phase, engine, median(times), Math.min(...times), Math.max(...times));
    }
  }
  return results;
}

const [output, engine, size, offset, mode] = process.argv.slice(2);
if (output === "--sample") {
  console.log(JSON.stringify(await measure(engine, Number(size), Number(offset), mode === "persistent")));
} else {
  if (!output || engine) throw new Error("Expected one output path");
  const results = [];
  for (const count of [255, 2046, 16383]) {
    for (const distance of [0, 7, 8, Math.floor(count / 2)]) {
      results.push(...compare(count, distance, "intermittent"));
    }
    results.push(...compare(count, 0, "persistent"));
  }
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify({ node: process.version, unit: "threadMs", results }, null, 2) + "\n");
}
