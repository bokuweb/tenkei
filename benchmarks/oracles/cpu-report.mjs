import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

function range(values) {
  assert.equal(values.length, 6);
  const sorted = values.toSorted((a, b) => a - b);
  const median = (sorted[2] + sorted[3]) / 2;
  return [median, sorted[0], sorted[5]].map(n => n.toFixed(2)).join(" ");
}

const files = process.argv.slice(2);
if (!files.length) files.push(...["cpu-single", "sustained-results", "sustained-repeat"].map(name =>
  new URL(name + ".json", import.meta.url)));
let reference;
for (const file of files) {
  const { trials, timings } = JSON.parse(readFileSync(file));
  assert.ok(timings.length, "no timing samples in " + file);
  assert.equal(trials.length, timings.some(t => t.shape.endsWith("shared")) ? 48 : 72);
  reference ??= trials;
  assert.deepEqual(trials, reference);
  console.log(String(file), "median min max");
  const multiple = new Set(timings.map(t => t.size)).size > 1;
  const label = t => multiple ? t.shape + "/" + t.size : t.shape;
  for (const shape of new Set(timings.map(label))) {
    const rows = timings.filter(t => label(t) === shape);
    const times = engine => rows.filter(t => t.engine === engine);
    for (const engine of ["tanstack", "baseline", "tenkei"]) {
      const samples = times(engine);
      console.log(shape, engine, "suite ms", range(samples.map(t => t.suiteMs)), "total ms", range(samples.map(t => t.ms)));
      if ("threadMs" in samples[0]) console.log(shape, engine, "thread ms", range(samples.map(t => t.threadMs)));
    }
    const work = t => [t.size, t.runs, t.calls, t.checks, t.converted, t.modeled, t.fresh, t.generated, t.replacements, t.swaps, t.sharedChecks, t.actual, t.expected];
    for (const key of "threadMs" in rows[0] ? ["suiteMs", "ms", "threadMs"] : ["suiteMs", "ms"]) {
      const before = times("baseline");
      const changes = times("tenkei").map((sample, i) => {
        assert.deepEqual(work(sample), work(before[i]));
        return 100 * (1 - sample[key] / before[i][key]);
      });
      console.log(shape, key, "paired reduction %", range(changes), "faster", changes.filter(x => x > 0).length);
    }
  }
}
