import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { measure, newReport, prepare } from "./oss-mutations.mjs";
import { histories } from "./oss-reach-histories.mjs";

const read = name => JSON.parse(readFileSync(new URL(name, import.meta.url), "utf8"));
const baseline = read("./oss-mutations.json");
// Keys are source paths in oss-mutations.json. Omitted paths run no histories.
export function replay(selection, { detailed = false, traceEffects = false } = {}) {
  for (const path of Object.keys(selection ?? {})) {
    assert.ok(baseline.files.some(f => f.path === path), `Unknown source: ${path}`);
  }
  const report = newReport();
  for (const field of ["oracles", "typescript", "timeoutMs"]) assert.equal(report[field], baseline[field]);

  for (const { name, version, path, sha256, unreached } of baseline.files) {
    const file = prepare(path);
    assert.deepEqual([file.name, file.version, file.sha256], [name, version, sha256]);
    const pairs = file.pairs.filter(({ mutant }) => unreached.includes(mutant.number));
    assert.deepEqual(pairs.map(({ mutant }) => mutant.number), unreached);
    const rows = [];
    const remaining = new Set(unreached);
    const times = {};
    const selected = selection === undefined
      ? histories[name].map(({ id }) => ({ id, sites: unreached }))
      : selection[path] ?? [];
    for (const { id, sites } of selected) {
      const history = histories[name].find(h => h.id === id);
      assert.ok(history, `Unknown history: ${path} ${id}`);
      const chosen = pairs.filter(({ mutant }) => sites.includes(mutant.number));
      assert.deepEqual(chosen.map(({ mutant }) => mutant.number), sites);
      assert.ok(!Object.hasOwn(times, id));
      const { result, runs, observations } = measure(file, history, chosen, { traceEffects });
      const reached = sites.filter(n => !result.unreached.includes(n));
      for (const n of reached) remaining.delete(n);
      const { both, oraclesOnly, tenkeiOnly } = result.groups;
      const oracles = [...both, ...oraclesOnly].sort((a, b) => a - b);
      const tenkei = [...both, ...tenkeiOnly].sort((a, b) => a - b);
      const { exceptions, effectsOnly, differences } = result;
      rows.push({ id, reached, oracles, tenkei, exceptions, effectsOnly, differences });
      if (detailed) rows.at(-1).observations = observations;
      times[id] = runs;
    }
    report.files.push({ name, version, path, sha256, unreached, histories: rows, remaining: [...remaining] });
    report.timing.runsMs[path] = times;
  }
  return report;
}

if (import.meta.main) {
  const report = replay();
  if (process.argv.includes("--check")) {
    const saved = read("./oss-reach.json");
    assert.deepEqual({ ...report, timing: null }, { ...saved, timing: null });
    const total = report.files.reduce((sum, f) => sum + f.unreached.length, 0);
    const remaining = report.files.reduce((sum, f) => sum + f.remaining.length, 0);
    console.log(`Verified ${total - remaining}/${total} previously unreached mutations`);
  } else {
    console.log(JSON.stringify(report, null, 2).replace(/\[[\s\d.,]+\]/g, list => list.replace(/\s+/g, "")));
  }
}
