import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runHistory } from "./history-vitest.mjs";

process.chdir(import.meta.dirname);
const dir = mkdtempSync(join(tmpdir(), "four-jobs-"));
const version = pkg => JSON.parse(readFileSync(pkg + "/package.json")).version;
const indexed = times => times.map((at, i) => [i, at]);
const seed = 42;
const report = {
  oracles: version("node_modules/@tanstack/oracles"),
  before: version("node_modules/queuefixed"),
  after: version("history-cases/equal/node_modules/p-queue"),
  seed, path: "0", runs: 1, trials: [],
};

function execute(input, release, engine, clock) {
  const row = runHistory({
    file: "history-cases/equal/window.test.mjs", dir, engine, version: release, id: "window", seed,
    extraEnv: { HISTORY_CLOCK: clock, ARRIVALS: JSON.stringify(input) },
  });
  for (const trace of [row.input, row.modelInput, row.checkInput]) assert.deepEqual(trace, input);
  assert.deepEqual(row.added, indexed(input));
  assert.equal(row.completed, input.length);
  assert.deepEqual(row.seen, row.started);
  const starts = row.started.map(([, at]) => at);
  assert.equal(starts.length, input.length);
  assert.deepEqual(row.started, indexed(starts));
  assert.ok(starts.every((t, i) => t >= input[i] && (!i || t >= starts[i - 1])));
  const index = starts.findIndex((t, i) => i && Math.floor(t / 100) === Math.floor(starts[i - 1] / 100));
  assert.equal(row.index ?? -1, index);
  if (release === "after") assert.equal(index, -1);
  return { starts, index, status: row.status };
}

try {
  for (const second of [99, 100]) {
    for (const third of [199, 200]) {
      for (const fourth of [200, 201]) {
        const input = [0, second, third, fourth];
        for (const release of ["before", "after"]) {
          const trial = { input, release };
          for (const clock of ["tanstack", "tenkei"]) {
            trial[clock] = execute(input, release, "tanstack", clock);
            assert.deepEqual(execute(input, release, "tenkei", clock), trial[clock]);
          }
          const deferred = execute(input, release, "tenkei", "deferred");
          assert.deepEqual(deferred, trial.tanstack);
          report.trials.push({ ...trial, deferred });
        }
      }
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
if (process.argv.includes("--check")) {
  assert.deepEqual(report, JSON.parse(readFileSync("history-four.json")));
  console.log("Verified four-job histories on both clocks");
} else {
  console.log(JSON.stringify(report, null, 2).replace(/\[[\s\d,]+\]/g, a => a.replace(/\s+/g, "")));
}
