import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createGapStore } from "../../npm/gap-store.ts";

const candidate = { id: "src.js:M1", key: "one", original: "true", replacement: "false" };

function fixture(t: { after(cleanup: () => void): void }) {
  const pkg = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-evidence-")));
  t.after(() => rmSync(pkg, { recursive: true, force: true }));
  const out = join(pkg, "gaps");
  const cache = join(pkg, ".tenkei", "gaps");
  const options = { pkg, out, settings: { seed: 42, tests: ["oracle.test.js"] } };
  const write = (name: string, value: string) => writeFileSync(join(pkg, name), value);
  write("src.js", "export default true;");
  write("oracle.test.js", "test");
  write("package-lock.json", "{}");
  let calls = 0;
  async function run(overrides: Partial<Parameters<typeof createGapStore>[0]> = {}, outcome = "killed") {
    const store = createGapStore({ ...options, ...overrides });
    const result = await store.check(candidate, async entry => {
      calls++;
      return { ...entry, outcome, laws: outcome === "killed" ? ["stock"] : [], evidence: [] };
    });
    store.finish();
    return { result, calls, ...store.stats };
  }
  return { run, cache, options, out, write };
}

test("persisted gap results require the same inputs and ignore report output", async t => {
  const { run, write, out } = fixture(t);
  const first = await run();
  assert.equal(first.ran, 1);
  mkdirSync(out);
  write("gaps/results.json", "{}");
  write("gaps/summary.md", "# Results");
  const repeat = await run();
  assert.equal(repeat.reused, 1);
  assert.equal(repeat.calls, 1);
  assert.deepEqual(repeat.result, first.result);
  for (const path of ["src.js", "oracle.test.js", "package-lock.json", "config.json"]) {
    write(path, "changed");
    assert.equal((await run()).ran, 1, path);
  }
  assert.equal((await run({ settings: { seed: 1 } })).ran, 1);
});

test("audit reports discrepancies, uses fresh evidence and replaces a stale decision", async t => {
  const { run } = fixture(t);
  await run();
  const audit = await run({ auditReuse: "1" }, "survived");
  assert.equal(audit.audited, 1);
  assert.equal(audit.result.outcome, "survived");
  assert.deepEqual(audit.mismatches, [candidate.id]);
  const repeat = await run();
  assert.equal(repeat.calls, 2);
  assert.equal(repeat.result.outcome, "survived");
  assert.equal((await run({ noStore: true })).ran, 1);
  assert.equal((await run()).result.outcome, "survived");
});

test("a damaged cache is a miss and environment values never appear in stored keys", async t => {
  const { run, cache } = fixture(t);
  const value = "fixture-environment-value";
  const previous = process.env.TENKEI_GAP_STORE_TEST;
  process.env.TENKEI_GAP_STORE_TEST = value;
  try {
    await run();
    const entry = join(cache, readdirSync(cache)[0]);
    const content = readFileSync(entry, "utf8");
    assert.ok(!content.includes(value));
    writeFileSync(entry, content.replace("killed", "survived"));
    assert.equal((await run()).ran, 1);
    process.env.TENKEI_GAP_STORE_TEST += "-changed";
    assert.equal((await run()).ran, 1);
  } finally {
    if (previous === undefined) delete process.env.TENKEI_GAP_STORE_TEST;
    else process.env.TENKEI_GAP_STORE_TEST = previous;
  }
});

test("changed inputs cannot be published as reusable evidence", async t => {
  const { options, write, run } = fixture(t);
  const store = createGapStore(options);
  await store.check(candidate, async entry => {
    write("src.js", "export default false;");
    return { ...entry, outcome: "survived", laws: [] };
  });
  assert.throws(() => store.finish(), /inputs changed/);
  assert.equal((await run()).ran, 1);
  for (const auditReuse of ["NaN", "2", "-0.1", ""]) {
    assert.throws(() => createGapStore({ ...options, auditReuse }), /fraction/);
  }
});

test("timed out audits invalidate an earlier kill", async t => {
  const { run } = fixture(t);
  await run();
  const result = await run({ auditReuse: "1" }, "timeout");
  assert.equal(result.result.outcome, "timeout");
  assert.deepEqual(result.mismatches, [candidate.id]);
  assert.equal((await run()).ran, 1);
});

test("explicit inputs invalidate evidence outside the package and in build directories", async t => {
  const { options, write, run } = fixture(t);
  const other = fixture(t);
  other.write("data.json", "1");
  mkdirSync(join(options.pkg, "target"));
  write("target/generated.js", "v1");
  const keys = { inputs: ["target/generated.js", join(other.options.pkg, "data.json")] };
  assert.equal((await run(keys)).ran, 1);
  assert.equal((await run(keys)).reused, 1);
  other.write("data.json", "2");
  assert.equal((await run(keys)).ran, 1);
  write("target/generated.js", "v2");
  assert.equal((await run(keys)).ran, 1);
  await assert.rejects(run({ inputs: ["missing"] }), /ENOENT/);
});

test("reuse and audit preserve ordinary failures independently of law verdicts", async t => {
  const { options } = fixture(t);
  async function check(project: string, auditReuse?: string) {
    const store = createGapStore({ ...options, auditReuse });
    const row = await store.check(candidate, async entry => ({
      ...entry, outcome: "survived", laws: [], evidence: [], ordinary_evidence: [{ project, law: "retail" }],
    }));
    store.finish();
    return { row, stats: store.stats };
  }
  const first = await check("east");
  const cached = await check("west");
  assert.equal(cached.stats.reused, 1);
  assert.deepEqual(cached.row, first.row);
  const audit = await check("west", "1");
  assert.deepEqual(audit.stats.mismatches, [candidate.id]);
  assert.deepEqual((await check("east")).row, audit.row);
});
