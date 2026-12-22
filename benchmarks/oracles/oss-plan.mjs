import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { loadTenkei, planMutationReplays } from "../../npm/dist/npm/node.js";
import { replay } from "./oss-reach.mjs";

const read = name => JSON.parse(readFileSync(new URL(name, import.meta.url), "utf8"));
const wasm = await loadTenkei();
const traceEffects = process.argv.includes("--effects");
const detailed = traceEffects || process.argv.includes("--observations");
const options = { detailed, traceEffects };
const saved = read("./oss-reach.json").files;
const files = detailed ? replay(undefined, options).files : saved;
if (detailed) {
  for (const [i, file] of files.entries()) {
    const histories = file.histories.map(({ observations, ...row }) => row);
    assert.deepEqual({ ...file, histories }, saved[i]);
  }
}
assert.equal(files.reduce((n, f) => n + f.unreached.length, 0), 153);

function history({ id, reached, oracles, tenkei, observations }) {
  for (const site of [...oracles, ...tenkei]) assert.ok(reached.includes(site));
  const outcomes = reached.map(site => ({
    site, observations: observations?.[site],
    detectedBy: Object.entries({ oracles, tenkei })
      .filter(([, sites]) => sites.includes(site)).map(([name]) => name),
  }));
  return { id, outcomes };
}

const selection = {};
for (const file of files) {
  const plan = planMutationReplays(wasm, {
    targets: file.unreached,
    histories: file.histories.map(history),
  });
  assert.deepEqual(plan.unreached, file.remaining);
  selection[file.path] = plan.selected;
}

// Compare fresh executions to the full corpus, independently of the planner.
const observations = rows => new Set(rows.flatMap(row =>
  history(row).outcomes.map(outcome => JSON.stringify(outcome))));
const rerun = replay(selection, options);
assert.deepEqual(rerun.files.map(f => f.path), files.map(f => f.path));
for (const [i, file] of files.entries()) {
  const actual = rerun.files[i];
  assert.deepEqual(actual.remaining, file.remaining);
  assert.deepEqual(actual.histories.map(({ id, reached }) => ({ id, sites: reached })), selection[file.path]);
  assert.deepEqual(observations(actual.histories), observations(file.histories));
  for (const row of actual.histories) {
    const original = file.histories.find(h => h.id === row.id);
    if (detailed) {
      for (const n of row.reached) assert.deepEqual(row.observations[n], original.observations[n]);
    }
    assert.deepEqual(row.differences, original.differences.filter(d => row.reached.includes(d.number)));
    for (const key of ["oracles", "tenkei", "effectsOnly"]) {
      assert.deepEqual(row[key], original[key].filter(n => row.reached.includes(n)));
    }
  }
}
const result = { selection };
if (detailed) {
  result.observations = Object.fromEntries(rerun.files.map(f => [
    f.path, Object.fromEntries(f.histories.map(h => [h.id, h.observations])),
  ]));
}
if (process.argv.includes("--check")) {
  const { timing, ...expected } = read(traceEffects ? "./oss-plan-effects.json" : detailed ? "./oss-plan-observations.json" : "./oss-plan.json");
  assert.deepEqual(result, expected);
  console.log("Verified selected OSS histories", Object.values(selection).flat().reduce((n, r) => n + r.sites.length, 0));
} else {
  console.log(JSON.stringify({ ...result, timing: rerun.timing }, null, 2).replace(/\[[\s\d.,]+\]/g, list => list.replace(/\s+/g, "")));
}
