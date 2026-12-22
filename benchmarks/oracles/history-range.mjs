import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { cases } from "./range-cases.mjs";
import { runHistory } from "./history-vitest.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "range-"));
const local = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;
const times = { tanstack: 0, tenkei: 0 };
const report = [];

function compare(id, version) {
  let histories;
  const row = { id, version };
  for (const view of ["final", "range"]) {
    const localFirst = version === "before" ? view === "range" : view === "final";
    row[view] = {};
    for (const engine of localFirst ? ["tenkei", "tanstack"] : ["tanstack", "tenkei"]) {
      const result = runHistory({
        file: "history-cases/range.test.mjs", dir, engine, version, id, seed: 42,
        allowMiss: true, extraEnv: { LOCAL_API: local, VIEW: view },
      });
      times[engine] += result.wallMs;
      histories ??= result.histories;
      assert.deepEqual(result.histories, histories);
      row[view][engine] = { status: result.status, differences: result.differences };
    }
  }
  const audits = histories.map(history => JSON.parse(wasm.auditSerial(JSON.stringify(history))));
  if (id === "sweep") {
    row.scans = histories.map(h => h.transactions[0].ranges[0]);
    row.rejected = audits.flatMap((audit, i) => audit.serializable ? [] : [i]);
  } else {
    row.history = histories[0];
    row.audit = audits[0];
    if (row.history.transactions.length > 1) {
      const unordered = structuredClone(row.history);
      for (const tx of unordered.transactions) delete tx.interval;
      row.withoutIntervals = JSON.parse(wasm.auditSerial(JSON.stringify(unordered)));
    }
  }
  report.push(row);
}

try {
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  for (const id of Object.keys(cases)) {
    for (const version of ["before", "after"]) compare(id, version);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.error("Vitest wall ms including startup", times);
if (process.argv.includes("--check")) assert.deepEqual(report, JSON.parse(readFileSync("history-range.json")));
else console.log(JSON.stringify(report, null, 2));
