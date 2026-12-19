import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { run } from "./runner.mjs";

function initialCopySamples(nodes, samples) {
  const frames = new Map(nodes.map(node => [node.id, node]));
  const initial = new Set();
  function include(id) {
    initial.add(id);
    for (const child of frames.get(id).children ?? []) include(child);
  }
  for (const { id, callFrame } of nodes) {
    if (callFrame.functionName === "historyCopier" && callFrame.url.endsWith("/laws.js")) include(id);
  }
  return samples.filter(id => initial.has(id)).length;
}

const args = process.argv.slice(2);
const single = args.includes("--single");
const dir = resolve(args.find(arg => !arg.startsWith("--")) ?? (single ? "target/oracles/cpu-single" : "target/oracles/cpu"));
process.chdir(import.meta.dirname);
mkdirSync(dir, { recursive: true });
mkdirSync(".generated", { recursive: true });
const summary = [];
const engines = args.includes("--baseline") ? ["tanstack", "baseline", "tenkei"] : ["tanstack", "tenkei"];
for (const engine of engines) {
  for (const shape of ["records", "nested", "shared", "nested-shared", "nested-child-shared", "nested-child-multi-shared"]) {
    const file = resolve(dir, engine + "-" + shape + ".cpuprofile");
    const log = file + ".json";
    for (const path of [file, log]) rmSync(path, { force: true });
    const { tests } = run(engine, "nested.test.mjs", true, {
      ORACLE_SEED: "42", TENKEI_STRICT: "0", REQUEST_ID: "months", REQUEST_RUNS: single ? "1" : "32",
      ...(single && { ORACLE_PROPERTY: "months", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated" }),
      REQUEST_SHAPE: shape, REQUEST_COPY: "readonly", REQUEST_COUNT: "16383", REQUEST_LOG: log, REQUEST_PROFILE: file,
    });
    const active = tests.filter(t => t.status !== "skipped");
    assert.equal(active.length, single || engine !== "tanstack" ? 1 : 4);
    assert.ok(active.every(t => t.status === "passed"));
    const { calls, checks, historyClones, modeled, converted, received, checked, actual, expected } = JSON.parse(readFileSync(log));
    const upstream = engine === "tanstack";
    assert.deepEqual([calls, checks], single ? [1, 1] : upstream ? [38, 32] : [33, 33]);
    const shared = shape.endsWith("shared");
    const unique = shared ? 10922 : 16383;
    assert.deepEqual([converted, modeled], [calls * unique, checks * unique]);
    if (shared) assert.deepEqual([received, checked], [converted, modeled]);
    assert.deepEqual([actual, expected], Array(2).fill(unique * 2628000000));
    const { nodes, samples } = JSON.parse(readFileSync(file));
    const hits = new Map();
    let cloneSamples = 0;
    for (const { callFrame, hitCount } of nodes) {
      if (callFrame.functionName === "structuredClone") cloneSamples += hitCount;
      const name = (callFrame.url.split("/").at(-1) || "V8") + " " + (callFrame.functionName || "(anonymous)");
      hits.set(name, (hits.get(name) ?? 0) + hitCount);
    }
    const top = Object.fromEntries([...hits].sort((a, b) => b[1] - a[1]).slice(0, 10));
    assert.ok(samples.length > 0 && Number.isInteger(historyClones));
    if (engine === "tenkei") assert.equal(historyClones, 0, shape);
    console.log(engine, shape, historyClones, cloneSamples, samples.length);
    const initialSamples = upstream ? null : initialCopySamples(nodes, samples);
    summary.push({ engine, shape, calls, checks, historyClones, cloneSamples, initialSamples, samples: samples.length, top });
  }
}
writeFileSync(resolve(dir, "summary.json"), JSON.stringify(summary, null, 2) + "\n");
