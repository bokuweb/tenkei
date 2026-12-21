import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { model } from "./burst.mjs";
import { runHistory } from "./history-vitest.mjs";

const profile = ["--holdout", "--paired"].includes(process.argv[2]) ? process.argv[2].slice(2) : "";
const start = profile === "paired" ? 57 : 47;
const seeds = profile ? Array.from({ length: 10 }, (_, i) => i + start) : [42, 43, 44, 45, 46];
const output = resolve(process.argv[profile ? 3 : 2] ?? join(import.meta.dirname,
  "history-limit" + (profile ? "-" + profile : "") + ".json"));
process.chdir(import.meta.dirname);
const versions = Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest", "limitA", "limitB"]
  .map(name => [name, JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version]));
const dir = mkdtempSync(join(tmpdir(), "history-limit-"));
const trials = [];
const repeats = profile ? 1 : 5;

function observations(input, version) {
  return input.map(history => {
    const expected = model(history);
    if (version === "before" && expected.result === "read") {
      expected.unhandled = expected.started.filter(i => history.jobs[i] !== "ok").map(() => "job");
    }
    return expected;
  });
}

try {
  for (const seed of seeds) {
    for (const id of ["sample", profile === "paired" ? "paired" : "swap"]) {
      const trial = { seed, id };
      for (const version of ["before", "after"]) {
        const engines = ["tanstack", "tenkei"];
        if (seed % 2) engines.reverse();
        const rows = trial[version] = {};
        for (let repeat = 0; repeat < repeats; repeat++) {
          for (const engine of engines) {
            const { input, actual, index, status, wallMs, testMs } = runHistory({
              file: "history-cases/limit.test.mjs", dir, engine, version, id, seed,
            });
            trial.input ??= input;
            assert.equal(input.length, 2);
            assert.deepEqual(input, trial.input);
            assert.deepEqual(actual, observations(input, version));
            rows.actual ??= actual;
            const witness = actual.findIndex(batch => batch.unhandled.length);
            assert.equal(index, witness === -1 ? undefined : witness);
            const row = rows[engine] ??= { index, status, wallMs: [], testMs: [] };
            assert.equal(index, row.index);
            assert.equal(status, row.status);
            row.wallMs.push(wallMs);
            row.testMs.push(testMs);
          }
          engines.reverse();
        }
      }
      if (id === "paired") {
        const control = structuredClone(trials.at(-1).input);
        const batch = control.find(h => h.jobs.length >= 2);
        if (batch) batch.jobs.splice(0, 2, "reject", "read");
        assert.deepEqual(trial.input, control);
      }
      if (id === "swap") {
        const original = trials.at(-1).input;
        assert.deepEqual(trial.input, original.map(({ jobs, ...rest }) => {
          if (jobs[0] === "read" && ["throw", "reject"].includes(jobs[1])) {
            jobs = [jobs[1], jobs[0], ...jobs.slice(2)];
          }
          return { ...rest, jobs };
        }));
      }
      trials.push(trial);
      console.log(seed, id, trial.before.tanstack.status, trial.before.tenkei.status);
    }
  }
  writeFileSync(output, JSON.stringify({
    node: process.version, versions, runs: 1, path: "0", repeats, trials,
  }, null, 2) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
