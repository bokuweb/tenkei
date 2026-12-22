import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { cases } from "./delivery-cases.mjs";
import { runHistory } from "./history-vitest.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();

const trials = [];
const pkg = path => JSON.parse(readFileSync(path + "/package.json")).version;
const report = {
  oracles: pkg("node_modules/@tanstack/oracles"), vitest: pkg("node_modules/vitest"),
  fastCheck: pkg("node_modules/fast-check"), seed: 42, trials,
};
const modes = ["default", "observe", "joined"];
const dir = mkdtempSync(join(import.meta.dirname, "node_modules", "delivery-"));
try {
  // Both adapters must resolve the Vitest instance that owns this test suite.
  cpSync("../../npm/dist", join(dir, "dist"), { recursive: true });
  const entry = pathToFileURL(join(dir, "dist/npm/vitest.js")).href;
  for (const { id, versions, input, operations, expected } of cases) {
    const worker = id.startsWith("map-");
    if (id.startsWith("tokio-")) {
      for (const [i, release] of ["before", "after"].entries()) {
        const lock = readFileSync("tokio-delivery/" + release + "/Cargo.lock", "utf8");
        assert.equal(lock.match(/name = "tokio"\s+version = "([^"]+)"/)?.[1], versions[i]);
      }
    } else assert.deepEqual(versions, worker
      ? [pkg("node_modules/limitA"), pkg("node_modules/limitB")]
      : [pkg("node_modules/queuefixed"), pkg("history-cases/equal/node_modules/p-queue")]);
    const trial = { id, versions, input, operations, modes: {} };
    for (const mode of modes) {
      const pair = mode === "joined" ? { joined: expected.map(([name]) => name) } : {};
      const phases = {};
      for (const version of ["before", "after"]) {
        const rows = pair[version] = {};
        phases[version] = {};
        for (const [key, engine] of [["baseline", "tanstack"], ["candidate", "tenkei"]]) {
          const { phases: received, wallMs, testMs, ...row } = runHistory({
            file: "history-cases/delivery.test.mjs", engine, dir, version, id,
            seed: 42, allowMiss: true, extraEnv: { DELIVERY_MODE: mode, DELIVERY_PACKAGE: entry },
          });
          assert.ok(wallMs > 0 && testMs > 0);
          assert.equal(row.budget.operations, operations);
          assert.deepEqual(row.events.filter(e => e.settled !== undefined),
            Array.from({ length: operations }, (_, i) => ({ settled: i })));
          assert.deepEqual(row.input, input);
          assert.equal(row.predicate, id);
          assert.equal(row.seed, 42);
          assert.equal(received.length, row.published.length);
          if (mode === "joined" || (mode === "observe" && key === "candidate")) {
            assert.deepEqual(row.seen, row.published);
          }
          rows[key] = { index: null, ...row };
          phases[version][key] = received;
        }
      }
      const audit = JSON.parse(wasm.auditDelivery(JSON.stringify(pair)));
      console.error(id, mode, audit.detection, audit.before);
      const trace = {
        clock: pair.before.baseline.clock, budget: pair.before.baseline.budget,
        events: pair.before.baseline.events, calls: pair.before.baseline.calls,
        checks: pair.before.baseline.checks, executions: pair.before.baseline.executions,
        before: pair.before.baseline.published, after: pair.after.baseline.published,
      };
      if (trial.trace) assert.deepEqual(trace, trial.trace);
      else trial.trace = trace;
      const summaries = version => Object.fromEntries(Object.entries(pair[version]).map(([key, row]) =>
        [key, { phases: phases[version][key], seen: row.seen.length, status: row.status, index: row.index }]));
      trial.modes[mode] = { audit, before: summaries("before"), after: summaries("after") };
    }
    trials.push(trial);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
if (process.argv.includes("--check")) assert.deepEqual(report, JSON.parse(readFileSync("history-delivery.json")));
else console.log(JSON.stringify(report, null, 2));
