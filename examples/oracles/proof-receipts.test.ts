import assert from "node:assert/strict";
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

test("expanded proofs use the original function when matching an asynchronous receipt", async t => {
  const { createHash } = await import("node:crypto");
  const target = "x86_64-unknown-linux-gnu";
  const source = "pub fn other() {}";
  const tenkei = cli(t, {
    kind: "expanded_function", function: "other", proof_subject: "isolated_function",
    target, source, toolchain: "nightly-2026-08-21", mir: "fn other() {}", features: [], no_default_features: false,
    receipt: {
      schema_version: 3, status: "selected_unit_verified", taint_reasons: [],
      scope: { kind: "selected_unit", roots: ["other"] },
      configuration: { crate_name: "subject", crate_root: "src/lib.rs", edition: "2021", target },
      sources: [{ relative_path: "src/lib.rs", sha256: createHash("sha256").update(source).digest("hex") }],
    },
  });
  const check = { tenkei, manifestPath: "Cargo.toml", proofDir: "proof", function: "stock" };
  const pending = proveExpanded(check);
  check.function = "other";
  await assert.rejects(pending, /requested expanded function/);
  await proveExpanded(check);
});
