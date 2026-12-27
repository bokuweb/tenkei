import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { runRustChecks } from "../../npm/rust-checks.ts";

function workspace(t: TestContext) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-evidence-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("a caller cannot drop a queued proof while Kani runs", async t => {
  const dir = workspace(t);
  const tenkei = join(dir, "tenkei");
  writeFileSync(tenkei, `#!/bin/sh
if [ "$1" = kani ]; then
  echo '{"backend":"kani","scope":"bounded_harness","status":"verified","harness":"stock"}'
else
  echo '{"schema_version":3,"status":"crate_verified","taint_reasons":[],"scope":{"kind":"crate"}}'
fi
`, { mode: 0o755 });
  const input = {
    kani: { tenkei, harness: "stock", source: "stock.rs" },
    proof: { tenkei, request: { manifestPath: "Cargo.toml", proofDir: "proof" } },
    createDriver: () => ({}),
  };
  const pending = runRustChecks(input);
  Reflect.deleteProperty(input, "proof");
  assert.deepEqual((await pending).rustChecks.map(check => check.backend), ["kani", "anneal"]);
});

const anneal = { backend: "anneal", subject: "direct_request", status: "crate_verified", detail: '{"kind":"crate"}' };

function verify(t: TestContext, batches: object[][], ...flags: string[]) {
  const cwd = workspace(t);
  const template = new URL("../../npm/template/oracles/laws.json", import.meta.url);
  const [law] = JSON.parse(readFileSync(template, "utf8"));
  writeFileSync(join(cwd, "laws.json"), JSON.stringify([law]));
  writeFileSync(join(cwd, "stock.oracle.test.js"), `
    const fs = require("node:fs");
    const [contract] = require("./laws.json");
    const emit = event => fs.appendFileSync(process.env.TENKEI_VERIFICATION, JSON.stringify(event) + "\\n");
    emit({ kind: "registered", file: contract.file, id: contract.id });
    emit({ kind: "completed", contract, count: 1, visits: [{path: "0", observations: []}] });
    const index = fs.existsSync("ran") ? 1 : 0;
    fs.writeFileSync("ran", "");
    for (const check of ${JSON.stringify(batches)}[index]) emit({ kind: "rust", check });
  `);
  // Supply successful model and mutation results so --full reaches its proof phase.
  writeFileSync(join(cwd, "cli.mjs"), `
    import { mkdirSync, writeFileSync } from "node:fs";
    if (process.argv[2] === "verify") console.log('{"status":"verified"}');
    if (process.argv[2] === "oracle-gaps") {
      mkdirSync("gaps");
      writeFileSync("gaps/results.json", JSON.stringify({
        options: { seed: "42" }, provisional: false, excluded: [], nondeterministic: [],
        baseline: [{file:"stock.oracle.test.js",passed:1,skipped:0,failed:0,replays:true}],
        results: [{ outcome: "killed", laws: ["stock.no_oversell"] }],
      }));
    }
  `);
  const url = new URL("../../npm/verification.ts", import.meta.url);
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  const result = spawnSync(process.execPath, ["--input-type=module", "-e",
    `import { verifyLaws } from "${url}"; await verifyLaws("verify-laws", ${JSON.stringify(["--json", ...flags])}, "cli.mjs");`],
    { cwd, encoding: "utf8", env });
  assert.ok(result.stdout, result.stderr);
  const report = JSON.parse(result.stdout);
  assert.equal(result.status, report.status === "passed" ? 0 : 1);
  return report;
}

test("full verification requires Anneal evidence in the proof phase", t => {
  const missing = verify(t, [[anneal], []], "--full");
  assert.equal(missing.status, "failed");
  assert.equal(missing.checks.anneal.status, "not_run");
  assert.equal(verify(t, [[], [anneal]], "--full").status, "passed");
});

test("strict verification detects a disappearing proof even when law visits agree", t => {
  const missing = verify(t, [[anneal], []], "--strict");
  assert.equal(missing.checks.determinism.status, "failed");
  const kani = { backend: "kani", subject: "bounded_harness", status: "verified", detail: "stock" };
  assert.equal(verify(t, [[anneal, kani], [kani, anneal]], "--strict").status, "passed");
  assert.equal(verify(t, [[anneal, anneal], [anneal]], "--strict").status, "failed");
});

test("failed and mismatched receipts cannot satisfy a backend requirement", t => {
  for (const change of [{ status: "proof_failed" }, { subject: "bounded_harness" }, { detail: "" },
    { status: "selected_unit_verified" }, { detail: "bad JSON" },
    { status: "selected_unit_verified", detail: '{"kind":"selected_unit","roots":[]}' }]) {
    const report = verify(t, [[{ ...anneal, ...change }]], "--require", "anneal");
    assert.equal(report.status, "failed");
    assert.notEqual(report.checks.anneal.status, "passed");
  }
});
