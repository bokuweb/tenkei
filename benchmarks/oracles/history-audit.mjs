import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import fc from "fast-check";
import { histories, operations, rules } from "./history-cases/matched/cases.mjs";

const wasm = await loadTenkei();
const classify = pair => JSON.parse(wasm.classifyPairedRegression(JSON.stringify(pair)));
const file = process.argv[2] ?? new URL("./history-matched.json", import.meta.url);
const { versions, trials } = JSON.parse(readFileSync(file));
assert.deepEqual([versions.before, versions.after], ["7.5.4", "7.8.6"]);
const groups = new Map();
for (const { id, seed, version, rows } of trials) {
  assert.ok(Object.hasOwn(rules, id) && Number.isSafeInteger(seed));
  assert.ok(["before", "after"].includes(version));
  const key = JSON.stringify([id, seed]);
  const pair = groups.get(key) ?? {};
  assert.ok(!pair[version], "Duplicate release " + key);
  assert.deepEqual(rows.map(r => r.engine).sort(), ["tanstack", "tenkei"]);
  const [input] = fc.sample(histories(rules[id]), { seed, numRuns: 1 });
  const evidence = engine => {
    const { engine: name, wallMs, testMs, ...row } = rows.find(r => r.engine === engine);
    assert.ok(wallMs > 0 && testMs > 0);
    assert.equal(name, engine);
    assert.deepEqual(row.input, input);
    assert.deepEqual(row.budget, { runs: 1, operations, path: "0", shrink: false });
    assert.equal(row.predicate, id);
    assert.equal(row.clock, "none");
    assert.deepEqual(row.expected, row.input.map(value => rules[id].expected[value]));
    return { ...row, seed };
  };
  pair[version] = { baseline: evidence("tanstack"), candidate: evidence("tenkei") };
  groups.set(key, pair);
}
const counts = { both: 0, baselineOnly: 0, candidateOnly: 0, neither: 0, notTriggered: 0 };
for (const id of Object.keys(rules)) {
  for (const seed of [42, 43, 44, 45, 46]) {
    const key = JSON.stringify([id, seed]);
    const pair = groups.get(key);
    assert.ok(pair?.before && pair.after, "Incomplete pair " + key);
    const result = classify(pair);
    assert.ok(Object.hasOwn(counts, result));
    counts[result]++;
    console.log(id, seed, result);
    groups.delete(key);
  }
}
assert.equal(groups.size, 0);
console.log(counts);
