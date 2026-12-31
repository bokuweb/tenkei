import assert from "node:assert/strict";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import fc from "fast-check";
import { createGapStore, isolateEnvironment } from "../../npm/gap-store.ts";

const candidate = { id: "src.js:M1", key: "one", original: "true", replacement: "false" };

function fixture(t: { after(cleanup: () => void): void }) {
  const pkg = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-evidence-")));
  t.after(() => rmSync(pkg, { recursive: true, force: true }));
  const out = join(pkg, "gaps");
  const home = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-cache-")));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  process.env.XDG_CACHE_HOME = home;
  const cache = join(home, "tenkei", "gaps");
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
    const saved = join(cache, readdirSync(cache)[0]);
    const entry = join(saved, readdirSync(saved)[0]);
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

/** Two checkouts of one repository, with the package in a subdirectory. */
function checkouts(t: { after(cleanup: () => void): void }) {
  const { cache } = fixture(t);
  const parent = realpathSync(mkdtempSync(join(tmpdir(), "tenkei-checkouts-")));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const first = join(parent, "app");
  mkdirSync(join(first, "packages/shop"), { recursive: true });
  mkdirSync(join(first, ".git"));
  writeFileSync(join(first, "packages/shop/price.js"), "1");
  writeFileSync(join(first, "shared.js"), "1");
  symlinkSync(join("..", "..", "shared.js"), join(first, "packages/shop/link.js"));
  // The second name starts with the first, so replacing a bare prefix would confuse them.
  const second = join(parent, "app-2");
  cpSync(first, second, { recursive: true, verbatimSymlinks: true });
  async function check(root: string, { settings = {}, edit = () => {}, bare = false, replacement = "false" }: { settings?: unknown; edit?: () => void; bare?: boolean; replacement?: string } = {}) {
    const pkg = join(root, "packages/shop");
    const store = createGapStore({ pkg, out: join(pkg, "gaps"), settings: bare ? {} : { pkg, settings } });
    const row = await store.check({ ...candidate, replacement }, async entry => {
      edit();
      return { ...entry, outcome: "killed", laws: ["price"], evidence: [{ difference: `at file://${pkg}/price.js:1 in ${parent}/app-20` }] };
    });
    store.finish();
    return { row, ...store.stats };
  }
  return { parent, first, second, cache, check };
}

test("a second checkout reuses results and reads its own paths in them", async t => {
  const { parent, first, second, check } = checkouts(t);
  assert.equal((await check(first)).ran, 1);
  const { row, reused } = await check(second);
  assert.equal(reused, 1);
  assert.deepEqual(row.evidence, [{ difference: `at file://${second}/packages/shop/price.js:1 in ${parent}/app-20` }]);
});

test("a checkout with any other file, dependency or outside path runs again", async t => {
  const { parent, first, second, check } = checkouts(t);
  await check(first);
  // These paths only end like a checkout's own path.
  assert.equal((await check(first, { settings: "/backup" + first })).ran, 1);
  assert.equal((await check(second, { settings: "/backup" + second })).ran, 1);
  mkdirSync(join(second, "node_modules/tax"), { recursive: true });
  // No version or lockfile entry shows this edit.
  for (const file of ["shared.js", "node_modules/tax/index.js", "packages/shop/price.js"]) {
    writeFileSync(join(second, file), "2");
    assert.equal((await check(second)).ran, 1, file);
    assert.equal((await check(second)).reused, 1, file);
  }
  assert.equal((await check(first)).reused, 1);
  // The same relative position does not make two directories outside the checkouts one input.
  assert.equal((await check(first, { settings: join(parent, "app-20") })).ran, 1);
  assert.equal((await check(first, { settings: join(parent, "app-30") })).ran, 1);
  mkdirSync(join(parent, "node_modules"));
  assert.equal((await check(first)).ran, 1);
});

test("a renamed file, a moved link and another replacement run again", async t => {
  const { first, check } = checkouts(t);
  const shop = join(first, "packages/shop");
  writeFileSync(join(first, "other.js"), "1");
  await check(first);
  renameSync(join(shop, "price.js"), join(shop, "prices.js"));
  assert.equal((await check(first)).ran, 1);
  rmSync(join(shop, "link.js"));
  symlinkSync(join("..", "..", "other.js"), join(shop, "link.js"));
  assert.equal((await check(first)).ran, 1);
  assert.equal((await check(first)).reused, 1);
  assert.equal((await check(first, { replacement: "null" })).ran, 1);
});

test("an edit of the package during a check in a repository rejects the check", async t => {
  const { first, check } = checkouts(t);
  await assert.rejects(check(first, { edit: () => writeFileSync(join(first, "packages/shop/price.js"), "2") }), /inputs changed/);
});

test("files that Vitest and pnpm rewrite on every run are not inputs", async t => {
  const { first, check } = checkouts(t);
  await check(first);
  const state = [".vite/vitest/abc/results.json", ".vite-temp/config.mjs", ".modules.yaml", ".pnpm-workspace-state-v1.json"];
  const write = (file: string) => {
    mkdirSync(join(first, file, ".."), { recursive: true });
    writeFileSync(join(first, file), "1");
  };
  for (const file of state) write("node_modules/" + file);
  assert.equal((await check(first)).reused, 1);
  for (const file of ["node_modules/.vite/deps/react.js", "src/.modules.yaml"]) {
    write(file);
    assert.equal((await check(first)).ran, 1, file);
  }
});

test("an edit elsewhere in the repository keeps the report and stores nothing", async t => {
  const { first, check } = checkouts(t);
  const { row, enabled } = await check(first, { edit: () => writeFileSync(join(first, "shared.js"), "2") });
  assert.equal(row.outcome, "killed");
  assert.equal(enabled, false);
  writeFileSync(join(first, "shared.js"), "1");
  assert.equal((await check(first)).ran, 1);
});

test("a package outside a repository shares nothing with its copy", async t => {
  const { first, second, check } = checkouts(t);
  for (const root of [first, second]) rmSync(join(root, ".git"), { recursive: true });
  for (const root of [first, second]) rmSync(join(root, "packages/shop/link.js"));
  // No setting names the package here, so only its location tells the two apart.
  const bare = { bare: true };
  assert.equal((await check(first, bare)).ran, 1);
  assert.equal((await check(first, bare)).reused, 1);
  assert.equal((await check(second, bare)).ran, 1);
});

test("a package below target is keyed by its own files", async t => {
  const { first, check } = checkouts(t);
  mkdirSync(join(first, "target/packages/shop"), { recursive: true });
  const file = join(first, "target/packages/shop/price.js");
  writeFileSync(file, "1");
  assert.equal((await check(join(first, "target"))).ran, 1);
  assert.equal((await check(join(first, "target"))).reused, 1);
  writeFileSync(file, "2");
  assert.equal((await check(join(first, "target"))).ran, 1);
});

test("a store that others can write is not used", async t => {
  const { first, cache, check } = checkouts(t);
  await check(first);
  chmodSync(cache, 0o777);
  const { ran, enabled } = await check(first);
  assert.deepEqual([ran, enabled], [1, false]);
});

test("old snapshots are removed and other files in the cache stay", async t => {
  const { first, cache, check } = checkouts(t);
  await check(first);
  const [old] = readdirSync(cache);
  utimesSync(join(cache, old), new Date(0), new Date(0));
  mkdirSync(join(cache, "notes"));
  utimesSync(join(cache, "notes"), new Date(0), new Date(0));
  writeFileSync(join(first, "shared.js"), "2");
  await check(first);
  assert.equal(existsSync(join(cache, old)), false);
  assert.equal(existsSync(join(cache, "notes")), true);
  assert.equal(readdirSync(cache).length, 2);
  const recent = Array.from({ length: 80 }, (_, i) => String(i).padStart(64, "0"));
  for (const name of recent) mkdirSync(join(cache, name));
  utimesSync(join(cache, recent[7]), new Date(Date.now() - 60_000), new Date(Date.now() - 60_000));
  await check(first);
  assert.equal(readdirSync(cache).length, 65);
  assert.equal(existsSync(join(cache, recent[7])), false);
  assert.equal((await check(first)).reused, 1);
});

test("shell session variables never reach the runs or the key", async t => {
  const { first, check } = checkouts(t);
  const saved = { ...process.env };
  t.after(() => {
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, saved);
  });
  const enter = (id: string) => {
    Object.assign(process.env, { SHLVL: id, AGENT_ID: id, AGENT_TURN: id, REGION: "east" });
    isolateEnvironment(first, ["AGENT_*"]);
    for (const name of ["SHLVL", "AGENT_ID", "AGENT_TURN"]) assert.equal(process.env[name], undefined);
    assert.equal(process.env.REGION, "east");
    assert.equal(process.env.PWD, first);
  };
  enter("1");
  await check(first);
  enter("2");
  assert.equal((await check(first)).reused, 1);
});

test("results are reused exactly when some checkout already had the same files", async t => {
  const names = ["shared.js", "packages/shop/price.js", "node_modules/tax/index.js"];
  const step = fc.record({ checkout: fc.nat(1), file: fc.nat(names.length - 1), text: fc.constantFrom("1", "2") });
  await fc.assert(fc.asyncProperty(fc.array(step, { minLength: 1, maxLength: 8 }), async steps => {
    const { first, second, check } = checkouts(t);
    const roots = [first, second];
    const seen = new Set<string>();
    const files = roots.map(() => names.map(() => "1"));
    for (const root of roots) for (const name of names) {
      mkdirSync(join(root, name, ".."), { recursive: true });
      writeFileSync(join(root, name), "1");
    }
    for (const { checkout, file, text } of steps) {
      files[checkout][file] = text;
      writeFileSync(join(roots[checkout], names[file]), text);
      const state = files[checkout].join();
      assert.equal((await check(roots[checkout])).reused, seen.has(state) ? 1 : 0);
      seen.add(state);
    }
  }), { seed: 42, numRuns: 25 });
});
