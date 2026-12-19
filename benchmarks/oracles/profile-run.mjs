import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { run } from "./runner.mjs";

function copySamples(nodes, samples) {
  const frames = new Map(nodes.map(node => [node.id, node]));
  const initial = new Set();
  const readers = new Set();
  function include(id, group) {
    if (group.has(id)) return;
    group.add(id);
    for (const child of frames.get(id).children ?? []) include(child, group);
  }
  for (const { id, callFrame } of nodes) {
    if (!callFrame.url.endsWith("/laws.js")) continue;
    if (callFrame.functionName === "historyCopier") include(id, initial);
    if (["copyPlan", "copy", "copyRow", "copyRows"].includes(callFrame.functionName)) include(id, readers);
  }
  return {
    initialSamples: samples.filter(id => initial.has(id)).length,
    readerSamples: samples.filter(id => readers.has(id) && !initial.has(id)).length,
  };
}

const args = process.argv.slice(2);
const sizes = args.includes("--sizes");
const single = args.includes("--single");
const fresh = args.includes("--fresh");
const replace = args.includes("--replace");
if (fresh && replace) throw new Error("choose fresh or replace");
if ((fresh || replace) && (!sizes || single)) throw new Error("--fresh or --replace requires --sizes and multiple runs");
const dir = resolve(args.find(arg => !arg.startsWith("--")) ?? (single ? "target/oracles/cpu-single" : "target/oracles/cpu"));
process.chdir(import.meta.dirname);
mkdirSync(dir, { recursive: true });
mkdirSync(".generated", { recursive: true });
const summary = [];
const engines = args.includes("--baseline") ? ["tanstack", "baseline", "tenkei"] : ["tanstack", "tenkei"];
for (const engine of engines) for (const size of sizes ? [255, 2046, 16383] : [16383]) {
  for (const shape of sizes ? ["records", "nested"] : ["records", "nested", "shared", "nested-shared", "nested-child-shared", "nested-child-multi-shared"]) {
    const file = resolve(dir, engine + "-" + (sizes ? size + "-" : "") + shape + ".cpuprofile");
    const log = file + ".json";
    for (const path of [file, log]) rmSync(path, { force: true });
    const { tests } = run(engine, "nested.test.mjs", true, {
      ORACLE_SEED: "42", TENKEI_STRICT: "0", REQUEST_ID: "months", REQUEST_RUNS: single ? "1" : "32",
      ...(single && { ORACLE_PROPERTY: "months", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated" }),
      REQUEST_REPLACE: replace ? "1" : "0",
      REQUEST_FRESH: fresh ? "1" : "0", REQUEST_SHAPE: shape, REQUEST_COPY: "readonly", REQUEST_COUNT: String(size), REQUEST_LOG: log, REQUEST_PROFILE: file,
    });
    const active = tests.filter(t => t.status !== "skipped");
    assert.equal(active.length, single || engine !== "tanstack" ? 1 : 4);
    assert.ok(active.every(t => t.status === "passed"));
    const { calls, checks, replacements, generated, historyClones, modeled, converted, received, checked, actual, expected } = JSON.parse(readFileSync(log));
    const upstream = engine === "tanstack";
    assert.deepEqual([calls, checks], single ? [1, 1] : upstream ? [38, 32] : [33, 33]);
    if (replace) assert.equal(replacements, checks);
    if (fresh) assert.ok(generated >= 32);
    const shared = shape.endsWith("shared");
    const unique = shared ? size / 3 * 2 : size;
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
    console.log(engine, size, shape, historyClones, cloneSamples, samples.length);
    const counts = upstream ? { initialSamples: null, readerSamples: null } : copySamples(nodes, samples);
    summary.push({ engine, shape, size, replacements, ...(fresh && { fresh, generated }), calls, checks, historyClones, cloneSamples, ...counts, samples: samples.length, top });
  }
}
writeFileSync(resolve(dir, "summary.json"), JSON.stringify(summary, null, 2) + "\n");
