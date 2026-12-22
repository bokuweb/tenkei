import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { planMutationReplays } from "../../npm/dist/npm/node.js";

// Compare one or more wasm-bindgen builds on disjoint histories. Each
// selection must retain every site, so no solver can finish early.
const builds = [];
const dirs = process.argv.slice(2);
for (const dir of dirs.length ? dirs : ["target/tenkei-wasm"]) {
  const wasm = await import(pathToFileURL(resolve(dir, "tenkei.js")).href);
  wasm.initSync({ module: readFileSync(resolve(dir, "tenkei_bg.wasm")) });
  builds.push({ dir, wasm });
}

for (const n of [18, 1000, 5000, 10000]) {
  const targets = Array.from({ length: n }, (_, i) => i + 1);
  const histories = targets.map(site => ({ id: "h" + site, outcomes: [{ site, detectedBy: [] }] }));
  const expected = { selected: targets.map(site => ({ id: "h" + site, sites: [site] }))
    .sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0), unreached: [] };
  const samples = builds.map(b => ({ ...b, ms: [] }));
  for (let pass = 0; pass <= 5; pass++) {
    for (const sample of samples) {
      const start = performance.now();
      const plan = planMutationReplays(sample.wasm, { targets, histories });
      if (pass) sample.ms.push(+(performance.now() - start).toFixed(3));
      assert.deepEqual(plan, expected);
    }
    samples.reverse();
  }
  for (const { dir, ms } of samples) console.log(n, dir, ms, ms.toSorted((a, b) => a - b)[2]);
}
