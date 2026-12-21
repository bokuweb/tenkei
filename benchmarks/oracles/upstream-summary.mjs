// Count an upstream registration once, even when several adapters or retries ran it.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const read = path => JSON.parse(readFileSync(path, "utf8"));
const prior = read(join(import.meta.dirname, "upstream-results.json"));
const self = read(join(import.meta.dirname, "upstream-self-results.json"));
const covered = new Map();
function add(file, count) {
  assert.ok(Number.isSafeInteger(count) && count >= 0);
  const total = (covered.get(file) ?? 0) + count;
  assert.ok(total <= prior.counts[file], file);
  covered.set(file, total);
}

for (const [file, count] of Object.entries(prior.gaps.upstream)) {
  assert.equal(count, prior.gaps.vitest[file]);
  add(file, count);
}
for (const [file, result] of Object.entries(prior.tanstack.results)) {
  const other = prior.vitest.results[file] ?? prior.tenkei.results[file];
  assert.equal(result.passed, other.passed + other.failed.length);
  add(file, result.passed);
}
for (const [file, result] of Object.entries(prior.children.tanstack)) {
  assert.deepEqual(result.selected, prior.children.tenkei[file].selected);
  add(file, result.selected.length);
}
const selfFile = "tests/oracle-property-self-oracle.test.ts";
assert.equal(self.revision, prior.revision);
const names = new Set(prior.children.tanstack[selfFile].selected);
for (const row of self.rows) {
  assert.ok(!names.has(row.name));
  names.add(row.name);
  for (const key of ["tanstack", "tenkei"]) assert.ok(["passed", "failed"].includes(row[key]));
}
add(selfFile, self.rows.length);
assert.equal(names.size, prior.counts[selfFile]);

const inputs = process.argv.slice(2);
let environment;
const seen = new Set();
const groups = {};
for (const input of inputs.length ? inputs : [join(import.meta.dirname, "upstream-tail-results.json")]) {
  const report = read(input);
  const { files, ...metadata } = report;
  environment ??= metadata;
  assert.deepEqual(metadata, environment, "incompatible comparison environments");
  assert.equal(report.revision, prior.revision);
  assert.equal(report.seed, prior.seed);
  for (const [file, data] of Object.entries(files)) {
    assert.ok(!seen.has(file), "duplicate file " + file);
    seen.add(file);
    const key = file.startsWith("oracle-gaps/") ? "tenkei" : file === "tests/package.test.ts" ? "ported" : "sharedTools";
    const group = groups[key] ??= { compared: 0, upstreamFailures: 0, localFailures: 0, bothFailed: 0 };
    if (file === "oracle-gaps/gap-report-oracle.property.test.mjs") assert.ok(Array.isArray(data.batches));
    const titles = new Set();
    for (const batch of data.batches ?? [data]) {
      if (!batch.upstream || !batch[key]) continue;
      const n = batch.upstream.executed;
      assert.equal(batch[key].executed, n);
      if (data.batches) {
        assert.equal(n, batch.selected.length);
        for (const name of batch.selected) {
          assert.ok(!titles.has(name), name);
          titles.add(name);
        }
      }
      for (const result of [batch.upstream, batch[key]]) {
        assert.ok(result.failed.length <= n);
        assert.equal(new Set(result.failed).size, result.failed.length);
        if (data.batches) assert.ok(result.failed.every(name => batch.selected.includes(name)));
      }
      add(file, n);
      group.compared += n;
      group.upstreamFailures += batch.upstream.failed.length;
      group.localFailures += batch[key].failed.length;
      group.bothFailed += batch[key].failed.filter(name => batch.upstream.failed.includes(name)).length;
    }
  }
}
const compared = [...covered.values()].reduce((sum, n) => sum + n, 0);
const pending = Object.fromEntries(Object.entries(prior.counts)
  .map(([file, count]) => [file, count - (covered.get(file) ?? 0)]).filter(([, n]) => n));
console.log(JSON.stringify({ collected: prior.collected, compared, pending, groups }, null, 2));
if (compared !== prior.collected) process.exitCode = 1;
