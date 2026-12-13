import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { analyzeInDaemon, stopDaemon } from "../../npm/gap-daemon.ts";
import { loadTenkei } from "../../npm/node.ts";

test("daemon analysis follows edits, recovers from parse errors and stops per package", async () => {
  const pkg = mkdtempSync(join(tmpdir(), "tenkei-daemon-"));
  const file = "stock.ts";
  const original = "export const available = (n: number) => n > 0";
  const edited = original.replace("n >", "n >=");
  const wasm = await loadTenkei();
  const analyze = (text: string) => analyzeInDaemon(pkg, file, text);
  try {
    assert.equal(await stopDaemon(pkg), false);
    const first = wasm.analyzeOracleSource(file, original);
    const second = wasm.analyzeOracleSource(file, edited);
    assert.notEqual(first, second);
    assert.deepEqual(await Promise.all([analyze(original), analyze(original)]), [first, first]);
    assert.equal(await analyze(edited), second);
    await assert.rejects(analyze("export const invalid = ;"), /stock\.ts/);
    assert.equal(await analyze(original), first);
    mkdirSync(join(pkg, "other"));
    assert.equal(await stopDaemon(join(pkg, "other")), false);
    assert.equal(await stopDaemon(pkg), true);
    assert.equal(await stopDaemon(pkg), false);
    assert.equal(await analyze(edited), second);
  } finally {
    await stopDaemon(pkg);
    rmSync(pkg, { recursive: true, force: true });
  }
});
