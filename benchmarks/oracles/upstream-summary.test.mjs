import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const script = join(import.meta.dirname, "upstream-summary.mjs");
const report = join(import.meta.dirname, "upstream-tail-results.json");
const run = (...files) => spawnSync(process.execPath, [script, ...files], { encoding: "utf8" });

test("coverage includes failures but excludes one-sided runs, retries and duplicates", t => {
  const full = run();
  assert.equal(full.status, 0, full.stderr);
  const { collected, compared, groups } = JSON.parse(full.stdout);
  assert.equal(collected, 37000);
  assert.equal(compared, collected);
  assert.equal(groups.tenkei.compared, 1489);
  assert.equal(groups.sharedTools.compared, 154);
  assert.equal(groups.ported.compared, 3);
  assert.match(run(report, report).stderr, /duplicate file/);

  const dir = mkdtempSync(join(tmpdir(), "tenkei-summary-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const copy = join(dir, "partial.json");
  const data = JSON.parse(readFileSync(report, "utf8"));
  const file = "oracle-gaps/gap-report-oracle.property.test.mjs";
  const batches = data.files[file].batches;
  const [first, second] = batches;
  const { tenkei } = first;
  delete first.tenkei;
  writeFileSync(copy, JSON.stringify(data));
  const partial = run(copy);
  assert.equal(partial.status, 1);
  assert.equal(JSON.parse(partial.stdout).pending[file], tenkei.executed);

  first.tenkei = tenkei;
  second.selected[0] = first.selected[0];
  writeFileSync(copy, JSON.stringify(data));
  assert.equal(run(copy).status, 1);
});
