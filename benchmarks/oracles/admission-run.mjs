import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { commands, faults, runs, seeds } from "./admission.mjs";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? import.meta.dirname + "/admission-results.json");
process.chdir(import.meta.dirname);
process.env.TZ = "UTC";
mkdirSync(".generated", { recursive: true });
const file = ".generated/admission.json";
const results = {
  node: process.version, platform: process.platform, arch: process.arch,
  dependencies: JSON.parse(readFileSync("package.json")).dependencies,
  runs, seeds, outcomes: {}, clean: [], mixed: [],
};

function execute(engine, seed, clean) {
  rmSync(file, { force: true });
  const { tests, ms } = run(engine, "admission.test.mjs", clean, { ORACLE_SEED: String(seed) });
  const { records, ms: suiteMs, sampling } = JSON.parse(readFileSync(file));
  const stream = fc.sample(commands, { seed, numRuns: runs });
  const failed = tests.filter(t => t.status === "failed");
  const outcomes = {};
  for (const version of ["limitA", "limitB"]) {
    for (const fault of clean ? ["clean"] : ["clean", ...faults]) {
      const id = version + "." + fault;
      const seen = records[id];
      if (engine === "tenkei" && !seen[0].mismatch) {
        assert.deepEqual(seen[0], seen[1]);
        seen.splice(1, 1);
      }
      const first = seen.findIndex(t => t.mismatch);
      const count = first < 0 ? runs : first + 1;
      assert.deepEqual(seen.slice(0, count).map(t => t.history), stream.slice(0, count));
      const failure = failed.find(t => t.fullName === id + (engine === "tenkei" ? "" : " random seed: generated"));
      if (first < 0) {
        assert.equal(seen.length, runs);
        assert.equal(failure, undefined);
        continue;
      }
      const message = failure?.failureMessages[0];
      const path = message?.match(/ORACLE_PATH=([0-9:]+)/)?.[1];
      assert.ok(path && message.includes("ORACLE_SEED=" + seed), message);
      assert.equal(Number(path.split(":")[0]), first);
      const reduced = seen.findLast(t => t.mismatch);
      assert.deepEqual(fc.sample(commands, { seed, path, numRuns: 1 }), [reduced.history]);
      outcomes[id] = { firstFailure: count, path, reduced };
    }
  }
  assert.equal(failed.length, Object.keys(outcomes).length);
  const digest = createHash("sha256").update(JSON.stringify(records)).digest("hex");
  return { outcomes, digest, timing: { ms, suiteMs, ...(engine === "tenkei" && !clean ? { sampling } : {}) } };
}

const engines = ["tanstack", "tenkei"];
for (const [i, seed] of [...seeds, ...seeds].entries()) {
  for (const clean of i % 2 ? [true, false] : [false, true]) {
    const samples = {};
    for (const engine of i % 2 ? engines.toReversed() : engines) samples[engine] = execute(engine, seed, clean);
    const { tanstack, tenkei } = samples;
    assert.deepEqual(tenkei.outcomes, tanstack.outcomes);
    assert.equal(tenkei.digest, tanstack.digest);
    const rows = clean ? results.clean : results.mixed;
    const previous = rows.find(row => row.seed === seed);
    if (previous) assert.equal(previous.digest, tenkei.digest);
    if (!clean) results.outcomes[seed] = tenkei.outcomes;
    rows.push({ seed, digest: tenkei.digest, tanstack: tanstack.timing, tenkei: tenkei.timing });
  }
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(results, null, 2) + "\n");
for (const [seed, outcomes] of Object.entries(results.outcomes)) {
  console.log(seed, Object.keys(outcomes));
  assert.deepEqual(Object.keys(outcomes), ["limitA", "limitB"].flatMap(v => faults.map(f => v + "." + f)));
}
