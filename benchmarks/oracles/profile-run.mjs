import { parseArgs } from "node:util";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { copySamples } from "./copy-samples.mjs";
import { replacementCount } from "./replacement-count.mjs";
import { run } from "./runner.mjs";

const { values, positionals } = parseArgs({
  options: {
    intermittent: { type: "boolean" }, swap: { type: "boolean" }, "replace-count": { type: "string" }, replace: { type: "boolean" }, fresh: { type: "boolean" },
    sizes: { type: "boolean" }, single: { type: "boolean" }, baseline: { type: "boolean" },
  },
  allowPositionals: true,
});
const { sizes, single, fresh } = values;
const replace = replacementCount(values);
const { swap, intermittent } = values;
if ([swap, intermittent, values.fresh, replace].filter(Boolean).length > 1) {
  throw new Error("Choose one of --swap, --intermittent, --fresh or --replace");
}
if ((fresh || replace || swap || intermittent) && (!sizes || single)) throw new Error("Input changes require --sizes and multiple runs");
const dir = resolve(positionals[0] ?? (single ? "target/oracles/cpu-single" : "target/oracles/cpu"));
process.chdir(import.meta.dirname);
mkdirSync(dir, { recursive: true });
mkdirSync(".generated", { recursive: true });
const summary = [];
const engines = values.baseline ? ["tanstack", "baseline", "tenkei"] : ["tanstack", "tenkei"];
for (const engine of engines) for (const size of sizes ? [255, 2046, 16383] : [16383]) {
  for (const shape of sizes ? ["records", "nested"] : ["records", "nested", "shared", "nested-shared", "nested-child-shared", "nested-child-multi-shared"]) {
    const file = resolve(dir, engine + "-" + (sizes ? size + "-" : "") + shape + ".cpuprofile");
    const log = file + ".json";
    for (const path of [file, log]) rmSync(path, { force: true });
    const { tests } = run(engine, "nested.test.mjs", true, {
      ORACLE_SEED: "42", TENKEI_STRICT: "0", REQUEST_ID: "months", REQUEST_RUNS: single ? "1" : "32",
      ...(single && { ORACLE_PROPERTY: "months", ORACLE_PATH: "0", ORACLE_UNIT: "random seed: generated" }),
      REQUEST_INTERMITTENT: intermittent ? "1" : "0",
      REQUEST_SWAP: swap ? "1" : "0", REQUEST_REPLACE: String(replace),
      REQUEST_FRESH: fresh ? "1" : "0", REQUEST_SHAPE: shape, REQUEST_COPY: "readonly", REQUEST_COUNT: String(size), REQUEST_LOG: log, REQUEST_PROFILE: file,
    });
    const active = tests.filter(t => t.status !== "skipped");
    assert.equal(active.length, single || engine !== "tanstack" ? 1 : 4);
    assert.ok(active.every(t => t.status === "passed"));
    const { calls, checks, replacements, swaps, sharedChecks, generated, historyClones, modeled, converted, received, checked, actual, expected } = JSON.parse(readFileSync(log));
    const upstream = engine === "tanstack";
    assert.deepEqual([calls, checks], single ? [1, 1] : upstream ? [38, 32] : [33, 33]);
    if (intermittent) assert.equal(sharedChecks, Math.floor(checks / 3));
    if (swap) assert.equal(swaps, checks);
    if (replace) assert.equal(replacements, checks * replace);
    if (fresh) assert.ok(generated >= 32);
    const shared = shape.endsWith("shared");
    const unique = shared ? size / 3 * 2 : size;
    assert.deepEqual([converted, modeled], [calls * unique, checks * unique]);
    if (shared) assert.deepEqual([received, checked], [converted, modeled]);
    assert.deepEqual([actual, expected], Array(2).fill(unique * 2628000000));
    const profile = JSON.parse(readFileSync(file));
    const { nodes, samples } = profile;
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
    const counts = copySamples(profile, upstream);
    summary.push({ engine, shape, size, replacements, swaps, sharedChecks, ...(fresh && { fresh, generated }), calls, checks, historyClones, cloneSamples, ...counts, samples: samples.length, top });
  }
}
writeFileSync(resolve(dir, "summary.json"), JSON.stringify(summary, null, 2) + "\n");
