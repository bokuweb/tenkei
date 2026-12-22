import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, loadavg, cpus } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { runHistory } from "./history-vitest.mjs";
import * as windowCase from "./async-queue.mjs";
import * as limit from "./async-limit.mjs";
import { clockBudget } from "./async-clock.mjs";
import { lifecycle } from "./async-lifecycle.mjs";

process.chdir(import.meta.dirname);
const wasm = await loadTenkei();
const seed = 42;
const dir = mkdtempSync(join(tmpdir(), "async-history-"));
const pkg = path => JSON.parse(readFileSync(path + "/package.json")).version;
const trials = [];
const timings = {
  node: process.version, platform: process.platform, arch: process.arch,
  cores: cpus().length, load: loadavg()[0], rows: [],
};
const report = {
  oracles: pkg("node_modules/@tanstack/oracles"), vitest: pkg("node_modules/vitest"),
  fastCheck: pkg("node_modules/fast-check"), seed, path: "0", runs: 1, shrink: false,
  clock: "vitest", ...clockBudget, trials,
};
function execute({ file, id }, input, version, engine) {
  const { observations, wallMs, testMs, ...row } = runHistory({
    file, dir, engine, version, id, seed, allowMiss: true,
    extraEnv: { ASYNC_INPUT: JSON.stringify(input) },
  });
  assert.ok(wallMs > 0 && testMs > 0);
  timings.rows.push({ trial: trials.length, version, engine, wallMs, testMs });
  assert.equal(row.engine, engine);
  assert.equal(row.clock, report.clock);
  assert.equal(row.predicate, id);
  assert.deepEqual(row.input, input);
  assert.deepEqual(row.budget, { runs: 1, operations: input.length, path: "0", shrink: false });
  assert.equal(row.schedule.maxEvents, report.maxEvents);
  assert.equal(row.schedule.until, report.until);
  assert.equal(observations.length, input.length);
  assert.deepEqual(row.expected, input.map(() => true));
  assert.ok(row.actual.every(value => typeof value === "boolean"));
  const first = row.actual.indexOf(false);
  assert.equal(row.index ?? -1, first);
  if (id === limit.id) {
    const order = input.map((_, i) => i).sort((a, b) => input[a][0] - input[b][0]);
    assert.deepEqual(observations.map(value => value.i), order);
    const completions = row.schedule.events.filter(event => event.kind === "complete");
    assert.deepEqual(completions.map(e => [e.id, e.at]), order.map(i => [i, input[i][0]]));
  }
  delete row.engine;
  return { evidence: { ...row, seed }, observations };
}

try {
  for (const subject of [windowCase.reset, windowCase, ...lifecycle, limit, ...windowCase.laterFixes]) {
    for (const [i, input] of subject.cases.entries()) {
      const trial = { id: subject.id, versions: subject.packages.map(pkg), input };
      const pair = {};
      for (const version of ["before", "after"]) {
        const order = ["tanstack", "tenkei"];
        if ((i % 2 === 0) === (version === "before")) order.reverse();
        const rows = Object.fromEntries(order.map(engine => [engine, execute(subject, input, version, engine)]));
        const { tanstack, tenkei } = rows;
        assert.deepEqual(tanstack.observations, tenkei.observations);
        const { actual, index, schedule, status } = tanstack.evidence;
        pair[version] = { baseline: tanstack.evidence, candidate: tenkei.evidence };
        trial[version] = {
          observations: tanstack.observations, actual, index: index ?? null,
          tanstack: status, tenkei: tenkei.evidence.status, events: schedule.events,
        };
      }
      const { calls, checks, executions } = pair.before.baseline;
      trial.counts = { calls, checks, executions };
      trial.result = JSON.parse(wasm.classifyPairedRegression(JSON.stringify(pair)));
      console.error(subject.id, i, trial.result);
      trial.sameScheduleAcrossVersions = isDeepStrictEqual(trial.before.events, trial.after.events);
      trials.push(trial);
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const summarize = rows => Object.fromEntries(
  ["both", "candidateOnly", "baselineOnly", "neither", "notTriggered"]
    .map(key => [key, rows.filter(row => row.result === key).length]),
);
report.summary = {
  all: summarize(trials),
  identicalAcrossVersions: summarize(trials.filter(t => t.sameScheduleAcrossVersions)),
};
console.error(report.summary);
if (process.argv.includes("--timings")) {
  writeFileSync("history-async-times.json", JSON.stringify(timings, null, 2)
    .replace(/\{\s+"trial":[^{}]+\}/g, row => row.replace(/\s+/g, "")) + "\n");
}
if (process.argv.includes("--check")) {
  assert.deepEqual(report, JSON.parse(readFileSync("history-async.json")));
} else {
  console.log(JSON.stringify(report, null, 2).replace(/\{\s+"kind":[^{}]+\}/g, event => event.replace(/\s+/g, "")));
}
