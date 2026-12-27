import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { proveAnneal, proveExpanded } from "../../npm/anneal.ts";
import { verifyKani } from "../../npm/kani.ts";

function cli(t: TestContext, receipt: object) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-receipt-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const tenkei = join(dir, "tenkei");
  writeFileSync(tenkei, `#!/bin/sh\ncat <<'JSON'\n${JSON.stringify(receipt)}\nJSON\n`, { mode: 0o755 });
  return tenkei;
}

function verifier(t: TestContext, fields: Record<string, unknown>) {
  const tenkei = cli(t, { backend: "kani", scope: "bounded_harness", status: "verified",
    harness: "stock", ...fields });
  return { tenkei, harness: "stock", source: "Cargo.toml" };
}

test("default Kani checks reject unexpected Cargo features and disabled defaults", async t => {
  for (const fields of [{ requested_features: ["mock"] }, { no_default_features: true },
    { requested_features: null }, { no_default_features: 0 }]) {
    await assert.rejects(verifyKani(verifier(t, fields)), /different Cargo feature/);
  }
});

test("Kani accepts omitted and explicit defaults and matching custom requests", async t => {
  await verifyKani(verifier(t, {}));
  await verifyKani(verifier(t, { requested_features: [], no_default_features: false }));
  const check = verifier(t, { requested_features: ["stock"], no_default_features: true });
  await verifyKani({ ...check, features: ["stock"], noDefaultFeatures: true });
  await assert.rejects(verifyKani({ ...check, features: ["other"], noDefaultFeatures: true }), /different Cargo feature/);
});

test("Kani validates the request sent to the process even if the caller reuses its options", async t => {
  const check = { ...verifier(t, { requested_features: ["mock"], no_default_features: false }), features: ["stock"] };
  const pending = verifyKani(check);
  check.features[0] = "mock";
  await assert.rejects(pending, /different Cargo feature/);

  const request = verifier(t, { harness: "other" });
  const verification = verifyKani(request);
  request.harness = "other";
  await assert.rejects(verification, /requested harness/);
});

test("Anneal checks the originally requested roots and generic arguments", async t => {
  const tenkei = cli(t, { schema_version: 3, status: "selected_unit_verified", taint_reasons: [],
    scope: { kind: "selected_unit", roots: ["other"], instantiations: [{ path: "count", args: ["u8"] }] } });
  const request = { manifestPath: "Cargo.toml", proofDir: "proof", select: ["stock"],
    instantiate: [{ path: "count", args: ["u32"] }] };
  const pending = proveAnneal(request, { tenkei });
  request.select[0] = "other";
  request.instantiate[0].args[0] = "u8";
  await assert.rejects(pending, /different selection/);
  await proveAnneal(request, { tenkei });
});

test("JavaScript callers cannot silently split a Cargo feature into characters", async t => {
  const check = verifier(t, { requested_features: ["a", "b"], no_default_features: false });
  // @ts-expect-error exercise the public JavaScript API with a scalar feature
  await assert.rejects(verifyKani({ ...check, features: "ab" }), /array of Cargo feature names/);
});

function expandedReport() {
  const target = "x86_64-unknown-linux-gnu";
  const source = "pub fn other() {}";
  return {
    kind: "expanded_function", function: "other", proof_subject: "isolated_function",
    target, source, toolchain: "nightly-2026-08-21", mir: "fn other() {}", features: [], no_default_features: false,
    receipt: {
      schema_version: 3, status: "selected_unit_verified", taint_reasons: [],
      scope: { kind: "selected_unit", roots: ["other"] },
      configuration: { crate_name: "subject", crate_root: "src/lib.rs", edition: "2021", target },
      sources: [{ relative_path: "src/lib.rs", sha256: createHash("sha256").update(source).digest("hex") }],
    },
  };
}

test("expanded proofs use the original function when matching an asynchronous receipt", async t => {
  const tenkei = cli(t, expandedReport());
  const check = { tenkei, manifestPath: "Cargo.toml", proofDir: "proof", function: "stock" };
  const pending = proveExpanded(check);
  check.function = "other";
  await assert.rejects(pending, /requested expanded function/);
  await proveExpanded(check);
});

test("expanded proofs must identify the exact generated Rust source", async t => {
  const report = expandedReport();
  const { receipt } = report;
  const [file] = receipt.sources;
  const verify = (data: object) => proveExpanded({
    tenkei: cli(t, data), manifestPath: "Cargo.toml", proofDir: "proof", function: "other",
  });
  await verify(report);
  await assert.rejects(verify({ ...report, source: "pub fn other() { panic!() }" }), /expanded function/);
  for (const sources of [undefined, [], [file, file], [{ ...file, relative_path: "src/other.rs" }],
    [{ ...file, sha256: "0".repeat(64) }]]) {
    await assert.rejects(verify({ ...report, receipt: { ...receipt, sources } }), /expanded function/);
  }
});

test("expanded proofs reject mismatched build settings and assumed stubs", async t => {
  const report = expandedReport();
  const { receipt } = report;
  const reject = (data: object) => assert.rejects(proveExpanded({
    tenkei: cli(t, data), manifestPath: "Cargo.toml", proofDir: "proof", function: "other",
  }), /expanded function/);
  await reject({ ...report, toolchain: "stable" });
  for (const change of [{ target: "other" }, { edition: "2024" }, { crate_name: "unrelated" },
    { crate_root: "other.rs" }, { assumed_stubs: ["other"] }, { assumed_stubs: null }]) {
    await reject({ ...report, receipt: { ...receipt, configuration: { ...receipt.configuration, ...change } } });
  }
  await reject({ ...report, receipt: { ...receipt, scope: { ...receipt.scope, assumed_stubs: ["other"] } } });
});
