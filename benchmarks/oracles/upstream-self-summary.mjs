import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const read = file => JSON.parse(readFileSync(file, "utf8"));
const prior = read(join(import.meta.dirname, "upstream-results.json"));
const self = read(join(import.meta.dirname, "upstream-self-results.json"));
const file = "tests/oracle-property-self-oracle.test.ts";
const names = [...prior.children.tanstack[file].selected, ...self.rows.map(row => row.name)].sort();
assert.equal(self.revision, prior.revision);
assert.equal(names.length, prior.counts[file]);
assert.equal(new Set(names).size, names.length);

export function summarize(reports, resume = false) {
  const rows = new Map();
  const outcomes = { both: 0, tanstackOnly: 0, tenkeiOnly: 0, neither: 0 };
  for (const report of reports) {
    assert.equal(report.revision, prior.revision);
    assert.equal(report.seed, prior.seed);
    assert.equal(report.collected, names.length);
    if (resume && report === reports[0]) {
      assert.ok(report.rows.length < report.selected && report.selected <= names.length, "expected interrupted first batch");
    } else {
      assert.equal(report.rows.length, report.selected, "unfinished batch");
    }
    for (const row of report.rows) {
      assert.ok(!rows.has(row.name), "duplicate " + row.name);
      for (const status of [row.tanstack, row.tenkei]) assert.ok(["passed", "failed"].includes(status));
      const t = row.tanstack === "passed";
      const k = row.tenkei === "passed";
      outcomes[t ? (k ? "both" : "tanstackOnly") : (k ? "tenkeiOnly" : "neither")]++;
      rows.set(row.name, row);
    }
  }
  assert.deepEqual([...rows.keys()].sort(), names, "expected exact public self-check inventory");
  return { revision: prior.revision, seed: prior.seed, collected: names.length, selected: rows.size,
    outcomes, rows: names.map(name => rows.get(name)) };
}

if (import.meta.main) {
  const resume = process.argv[2] === "--resume";
  const { rows, ...summary } = summarize(process.argv.slice(resume ? 3 : 2).map(read), resume);
  const header = JSON.stringify(summary, null, 2).slice(0, -2);
  console.log(header + ',\n  "rows": [\n    ' + rows.map(row => JSON.stringify(row)).join(",\n    ") + "\n  ]\n}");
}
