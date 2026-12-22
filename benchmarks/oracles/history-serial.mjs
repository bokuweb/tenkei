import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { runHistory } from "./history-vitest.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
function checkSingleKey() {
  const values = [null, 0, 1];
  const maps = [{}, ...values.map(x => ({ x }))];
  const operations = maps.flatMap(reads => maps.map(writes => ({ reads, writes })));
  for (const start of values) for (const end of values) {
    for (const a of operations) for (const b of operations) {
      const transactions = [{ id: "a", ...a }, { id: "b", ...b }];
      const input = { initial: { x: start }, transactions, final: { x: end } };
      const orders = [transactions, transactions.toReversed()].filter(([first, second]) => {
        const mid = "x" in first.writes ? first.writes.x : start;
        return (!("x" in first.reads) || first.reads.x === start) &&
          (!("x" in second.reads) || second.reads.x === mid) &&
          ("x" in second.writes ? second.writes.x : mid) === end;
      });
      const result = JSON.parse(wasm.auditSerial(JSON.stringify(input)));
      assert.equal(result.serializable, orders.length > 0, JSON.stringify(input));
      if (!orders.length) assert.equal(result.order, null);
      else assert.ok(orders.some(order => isDeepStrictEqual(order.map(tx => tx.id), result.order)));
    }
  }
}

checkSingleKey();
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "serial-"));
const local = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;
const report = [];
const times = { tanstack: 0, tenkei: 0 };

function compare(id, version) {
  const row = { id, version };
  for (const view of ["final", "serial"]) {
    row[view] = {};
    const localFirst = version === "before" ? view === "serial" : view === "final";
    const engines = localFirst ? ["tenkei", "tanstack"] : ["tanstack", "tenkei"];
    for (const engine of engines) {
      const result = runHistory({
        file: "history-cases/serial.test.mjs", dir, engine, version, id, seed: 42,
        allowMiss: true, extraEnv: { LOCAL_API: local, VIEW: view },
      });
      times[engine] += result.wallMs;
      row.raw ??= result.raw;
      assert.deepEqual(result.raw, row.raw);
      const broken = version === "before" && !["independent", "get"].includes(id);
      assert.equal(result.valid, !(broken && (view === "serial" || id !== "repair")));
      if (view === "serial") {
        row.audit ??= JSON.parse(wasm.auditSerial(JSON.stringify(row.raw.history)));
        assert.equal(row.audit.serializable, result.valid);
        if (result.valid) assert.ok(result.orders.some(order => isDeepStrictEqual(order, row.audit.order)));
        else assert.equal(row.audit.order, null);
      }
      row[view][engine] = result.status;
    }
  }
  report.push(row);
}

try {
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  for (const id of ["cycle", "skew", "reverse", "repair", "missing", "get", "independent"]) {
    for (const version of ["before", "after"]) compare(id, version);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.error("Vitest wall ms including startup", times);
if (process.argv.includes("--check")) assert.deepEqual(report, JSON.parse(readFileSync("history-serial.json")));
else console.log(JSON.stringify(report, null, 2));
