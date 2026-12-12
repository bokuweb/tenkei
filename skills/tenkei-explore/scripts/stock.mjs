import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const cli = resolve(process.argv[2] ?? "node_modules/tenkei/npm/cli.js");
const dir = mkdtempSync(join(tmpdir(), "tenkei-stock-"));
function run(expected, ...args) {
  const result = spawnSync(process.execPath, [cli, ...args], { cwd: dir, encoding: "utf8" });
  if (result.error) throw result.error;
  assert.equal(result.status, expected, result.stderr || result.stdout);
  return result;
}
try {
  run(0, "init", "shop");
  const replay = ["replay", "stock.no_oversell", "shop/stock.itf.json", "shop/driver.js"];
  const baseline = run(0, ...replay);
  console.log(baseline.stdout.trim());
  const driver = join(dir, "shop/driver.js");
  const original = readFileSync(driver, "utf8");
  const fault = original.replace("remaining > 0", "remaining >= 0");
  assert.notEqual(fault, original, "The stock driver has changed. Check the guard before injecting this fault.");
  writeFileSync(driver, fault);
  const mismatch = JSON.parse(run(1, ...replay).stderr);
  assert.deepEqual(mismatch, { law: "stock.no_oversell", step: 2, path: "/accepted", expected: false, actual: true });
  console.log(JSON.stringify(mismatch));
} finally {
  rmSync(dir, { recursive: true, force: true });
}
