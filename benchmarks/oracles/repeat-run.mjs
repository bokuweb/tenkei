import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import fc from "fast-check";
import { run } from "./runner.mjs";

const output = resolve(process.argv[2] ?? resolve(import.meta.dirname, "repeat-results.json"));
process.chdir(import.meta.dirname);
mkdirSync(".generated", { recursive: true });
const log = resolve(".generated/repeat.json");
const ids = fc.sample(fc.integer({ min: 1, max: 999999 }), { seed: 0, numRuns: 256 });
assert.equal(new Set(ids.slice(0, 6)).size, 6);
const { qsfixed, "@tanstack/oracles": tanstack, "fast-check": fastCheck, vitest } =
  JSON.parse(readFileSync("package.json")).dependencies;
const report = {
  node: process.version, platform: process.platform, arch: process.arch, qsfixed, tanstack, fastCheck, vitest,
  seed: 0, inputs: ids.slice(0, 6), trials: [], timings: [],
};

function measure(engine, runs) {
  const upstream = engine === "tanstack";
  const count = upstream ? 3 : engine === "tenkei" ? 1 : Number(engine);
  rmSync(log, { force: true });
  const { tests, ms } = run(upstream ? "tanstack" : "tenkei", "repeat.test.mjs", true, {
    ORACLE_SEED: "0", TENKEI_STRICT: "0", REPEAT_LOG: log, REPEAT_RUNS: String(runs),
    REPEAT_FIRST: upstream || engine === "tenkei" ? "" : engine,
  });
  const { rows, suiteMs } = JSON.parse(readFileSync(log));
  const inputs = ids.slice(0, runs);
  const targets = runs === 6 ? ["driver", "model"].flatMap(side => inputs.map(id => side + "." + id)) : [];
  assert.deepEqual(rows.map(row => row.id), ["clean.0", ...targets]);
  assert.equal(tests.length, rows.length * (upstream ? 4 : 1));
  for (const row of rows) {
    const [side, target] = row.id.split(".");
    const index = inputs.indexOf(Number(target));
    const hit = index >= 0 && index < count && (!upstream || side === "driver");
    const group = tests.filter(t => t.fullName === row.id || t.fullName.startsWith(row.id + " "));
    assert.equal(group.length, upstream ? 4 : 1);
    const failures = group.filter(t => t.status === "failed");
    assert.equal(failures.length, Number(hit), row.id);
    if (hit) {
      const message = failures[0].failureMessages[0];
      if (upstream) {
        assert.equal(failures[0].fullName, row.id + " determinism: generated " + index);
        assert.match(message, /recorded different traces at observation 0/);
      } else {
        const field = side === "driver" ? "observations step 0" : "expected";
        assert.ok(message.includes("path " + index + " was nondeterministic in " + field), message);
      }
    }
    const visited = !upstream && hit ? inputs.slice(0, index + 1) : inputs;
    const sequence = visited.flatMap((id, i) => i < count ? [id, id] : [id]);
    const drivers = upstream ? [...inputs, ...inputs.slice(0, 3).flatMap(id => [id, id])] : sequence;
    assert.deepEqual(row.drivers, drivers);
    assert.deepEqual(row.models, upstream ? inputs : sequence);
    assert.equal(row.checks, row.models.length);
    const calls = side === "driver" ? row.drivers : row.models;
    assert.equal(row.visits, calls.filter(value => value === Number(target)).length);
    const work = { calls: drivers.length, checks: row.checks };
    if (runs === 6) report.trials.push({ engine, id: row.id, ...work, visits: row.visits, detected: !!failures.length });
    else report.timings.push({ engine, runs, ...work, ms, suiteMs });
  }
}

const engines = ["tanstack", "tenkei", "6"];
for (const engine of [...engines, "3"]) measure(engine, 6);
for (let i = 0; i < 3; i++) {
  const order = [...engines.slice(i), ...engines.slice(0, i)];
  for (const engine of [...order, ...order.toReversed()]) measure(engine, 256);
}
mkdirSync(dirname(output), { recursive: true });
writeFileSync(output, JSON.stringify(report, null, 2) + "\n");
