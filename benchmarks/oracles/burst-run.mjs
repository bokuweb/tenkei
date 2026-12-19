import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { profiles, model } from "./burst.mjs";
import { run } from "./runner.mjs";

const args = process.argv.slice(2);
const profile = args[0]?.startsWith("--") ? args.shift().slice(2) : "burst";
if (!Object.hasOwn(profiles, profile)) throw new Error("Unknown profile " + profile);
const { histories, baseline, gap, dual, budgets } = profiles[profile];
const delayed = profile !== "burst";
const output = resolve(args[0] ?? import.meta.dirname + "/" + profile + "-results.json");
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
mkdirSync(".generated", { recursive: true });
const file = ".generated/burst.json";
const seeds = [1, 42, 20261108];
const engines = ["tanstack", "tenkei"];
const results = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  ...(delayed ? { delay: [2, 6] } : {}),
  ...(gap ? { baseline: dual ? "producer rejection" : "queue only", gap: [2, 5] }
    : delayed ? { baseline: "one turn" } : {}),
  budgets, runs: 128, outcomes: {}, fixed: [], mixed: [],
};

function execute(engine, seed, fixed, path) {
  rmSync(file, { force: true });
  const variables = { ORACLE_SEED: String(seed), BURST_PROFILE: profile };
  if (path) Object.assign(variables, {
    ORACLE_PROPERTY: "limitA.full", ORACLE_UNIT: "random seed: generated", ORACLE_PATH: path,
  });
  const { tests, ms } = run(engine, "burst.test.mjs", fixed, variables);
  const { records, suiteMs } = JSON.parse(readFileSync(file));
  const failures = tests.filter(t => t.status === "failed");
  assert.equal(failures.length, fixed ? 0 : 1, JSON.stringify(failures.map(t => t.fullName)));
  let reported;
  if (!fixed) {
    assert.equal(failures[0].fullName, engine === "tenkei" ? "limitA.full" : "limitA.full random seed: generated");
    const message = failures[0].failureMessages[0];
    reported = message.match(/ORACLE_PATH=([0-9:]+)/)?.[1];
    assert.ok(reported && message.includes("ORACLE_SEED=" + seed), message);
    if (path) assert.equal(reported, path);
  }
  for (const [id, seen] of Object.entries(records)) {
    if (path && id !== "limitA.full") {
      assert.equal(seen.length, 0);
      continue;
    }
    if (!path && engine === "tenkei" && !(id === "limitA.full" && seen[0].actual.unhandled.length)) {
      assert.deepEqual(seen[0], seen[1]);
      seen.splice(1, 1);
    }
    for (const { history, actual } of seen) {
      const expected = model(history);
      if (id.startsWith("limitA.") && expected.result === "read") {
        expected.unhandled = expected.started.filter(i => history.jobs[i] !== "ok").map(() => "job");
      }
      if (delayed) {
        expected.early = [];
        const batches = Math.ceil(expected.started.length / history.capacity);
        expected.turns = (history.gap ?? 0) + batches * history.delay + 1;
        if (budgets) {
          expected.snapshots = budgets.map(turns => ({
            turns,
            producers: [history.gap <= turns ? "read" : "pending", "pending", "accepted"],
            unhandled: expected.started.filter(i => id.startsWith("limitA.") && history.jobs[i] === "reject"
              && history.gap + (1 + Math.floor(i / history.capacity)) * history.delay <= turns).map(() => "job"),
          }));
        }
        if (dual) expected.firstError = "read";
        else if (history.gap) expected.queueOnlyTurns = 1;
      }
      assert.deepEqual(actual, expected);
    }
  }
  return { records, reported, timing: { ms, suiteMs } };
}

function check(seed, fixed, { records, reported }) {
  const stream = fc.sample(histories, { seed, numRuns: results.runs }).map(h => ({ ...h }));
  for (const id of ["limitB." + baseline, "limitB.full", ...(fixed ? [] : ["limitA." + baseline])]) {
    assert.deepEqual(records[id].map(t => t.history), stream);
  }
  if (fixed) return;
  const leaked = t => t.actual.unhandled.length > 0;
  const old = records["limitA." + baseline];
  const first = old.findIndex(leaked);
  assert.ok(first >= 0);
  assert.equal(Number(reported.split(":")[0]), first);
  const seen = records["limitA.full"];
  assert.deepEqual(seen.slice(0, first + 1), old.slice(0, first + 1));
  const reduced = seen.findLast(leaked);
  for (const engine of engines) {
    const replay = execute(engine, seed, false, reported);
    assert.deepEqual(replay.records["limitA.full"], [reduced]);
  }
  return {
    ...(delayed ? { turns: old.map(t => t.actual.turns).reduce((counts, turn) => {
      counts[turn] = (counts[turn] ?? 0) + 1;
      return counts;
    }, {}) } : {}),
    ...(budgets ? { atBudget: budgets.map((turns, i) => ({
      turns,
      producerRejected: old.filter(t => t.actual.snapshots[i].producers[0] === "read").length,
      historiesWithUnhandled: old.filter(t => t.actual.snapshots[i].unhandled.length).length,
    })) } : {}),
    ...(dual ? { producerOnly: old.filter(t => !leaked(t)).length } : {}),
    historiesWithUnhandled: old.filter(leaked).length,
    afterClear: old.filter(t => leaked(t) && t.history.clear).length,
    firstFailure: first + 1, path: reported, reduced,
  };
}

results.strictExit = {};
for (const version of ["limitA", "limitB"]) {
  const child = spawnSync(process.execPath, ["--unhandled-rejections=strict", "burst-strict.mjs", version, delayed ? "3" : "0", gap ? "2" : "0"],
    { encoding: "utf8", timeout: 5000 });
  assert.equal(child.stdout.trim(), "caught read");
  assert.equal(child.status, version === "limitA" ? 1 : 0, child.stderr);
  if (child.status) assert.match(child.stderr, /Error: job/);
  results.strictExit[version] = child.status;
}

for (const [i, seed] of [...seeds, ...seeds].entries()) {
  for (const fixed of i % 2 ? [true, false] : [false, true]) {
    const samples = {};
    for (const engine of i % 2 ? engines.toReversed() : engines) samples[engine] = execute(engine, seed, fixed);
    const { tanstack, tenkei } = samples;
    assert.deepEqual(tenkei.records, tanstack.records);
    assert.equal(tenkei.reported, tanstack.reported);
    const digest = createHash("sha256").update(JSON.stringify(tenkei.records)).digest("hex");
    const rows = fixed ? results.fixed : results.mixed;
    const prior = rows.find(row => row.seed === seed);
    if (prior) assert.equal(prior.digest, digest);
    else {
      const outcome = check(seed, fixed, tenkei);
      if (outcome) results.outcomes[seed] = outcome;
    }
    rows.push({ seed, digest, tanstack: tanstack.timing, tenkei: tenkei.timing });
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
