import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { Session } from "node:inspector/promises";
import { registerHooks } from "node:module";
import { dirname } from "node:path";

const size = 16383;
const phases = ["shared", "released", "separate"];
const cycles = 6;

async function sample(engine, heap) {
  const folder = engine === "baseline" ? "baseline/" : "";
  const url = new URL("../../npm/dist/" + folder + "npm/laws.js", import.meta.url).href;
  const hooks = registerHooks({
    load(id, context, next) {
      const result = next(id, context);
      if (id !== url) return result;
      return { ...result, source: result.source + "\nexport { historyCopier };" };
    },
  });
  const { historyCopier } = await import(url);
  hooks.deregister();
  const input = Array.from({ length: size }, () => ({ amount: 1, unit: "months" }));
  const last = input.at(-1);
  const brands = {};
  const session = new Session();
  if (heap) session.connect();
  const rows = [];
  for (let step = -2; step < cycles * phases.length; step++) {
    const phase = phases[step % phases.length];
    input[size - 1] = phase === "shared" ? input[size - 4] : last;
    if (heap && phase) {
      await session.post("HeapProfiler.startSampling", {
        samplingInterval: 8192, includeObjectsCollectedByMajorGC: true, includeObjectsCollectedByMinorGC: true,
      });
    }
    const start = process.threadCpuUsage();
    const snapshot = historyCopier(input, brands);
    const initial = process.threadCpuUsage(start);
    const middle = process.threadCpuUsage();
    const copies = [snapshot.copy(), snapshot.copy(), snapshot.copy()];
    const readers = process.threadCpuUsage(middle);
    if (!phase) continue;
    if (heap) {
      const { profile: { head } } = await session.post("HeapProfiler.stopSampling");
      const row = { phase, initialBytes: 0, readerBytes: 0, prefixBytes: 0 };
      function visit(node, scope, prefix = false) {
        const name = node.callFrame.functionName;
        if (name === "historyCopier") scope = "initialBytes";
        if (name === "copy" || name === "copyRows") scope = "readerBytes";
        if (scope) row[scope] += node.selfSize;
        prefix ||= name === "indexPrefix";
        if (prefix) row.prefixBytes += node.selfSize;
        for (const child of node.children) visit(child, scope, prefix);
      }
      visit(head);
      assert.ok(row.initialBytes && row.readerBytes);
      rows.push(row);
    } else {
      rows.push({ phase, initialUs: initial.user + initial.system, readerUs: readers.user + readers.system });
    }
    for (const copy of copies) {
      assert.equal(copy.at(-4).amount, 1);
      copy.at(-4).amount++;
      assert.equal(copy.at(-1).amount, phase === "shared" ? 2 : 1);
    }
    assert.equal(input.at(-4).amount, 1);
    assert.equal(snapshot.history.at(-4).amount, 1);
  }
  if (heap) session.disconnect();
  assert.equal(rows.length, cycles * phases.length);
  return rows;
}

const [output, engine, mode] = process.argv.slice(2);
if (output === "--sample") {
  console.log(JSON.stringify(await sample(engine, mode === "heap")));
} else {
  const results = [];
  const engines = ["baseline", "tenkei"];
  for (let round = 0; round < 6; round++) {
    for (const engine of engines) {
      const run = mode => JSON.parse(execFileSync(process.execPath, [import.meta.filename, "--sample", engine, mode]));
      results.push({ round, engine, cpu: run("cpu"), heap: run("heap") });
    }
    engines.reverse();
  }
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, JSON.stringify({ node: process.version, size, cycles, results }, null, 2) + "\n");
}
