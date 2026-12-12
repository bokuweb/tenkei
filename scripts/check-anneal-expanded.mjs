import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { proveExpanded } from "../npm/anneal.ts";

process.chdir(join(import.meta.dirname, ".."));
const run = (cmd, args) => execFileSync(cmd, args, { stdio: "inherit" });
run("cargo", ["build", "--locked", "--bin", "tenkei"]);
const dir = mkdtempSync(join(tmpdir(), "tenkei-expanded-"));
try {
  for (const name of ["adapter", "generated", "policy", "checkout"]) {
    const path = "examples/reservation/" + name;
    cpSync(path + "/src", join(dir, name, "src"), { recursive: true });
    cpSync(path + "/Cargo.toml", join(dir, name, "Cargo.toml"));
  }
  const request = {
    tenkei: resolve(process.env.CARGO_TARGET_DIR ?? "target", "debug/tenkei"),
    manifestPath: join(dir, "generated/Cargo.toml"),
    proofDir: resolve("examples/anneal"),
    function: "orders::can_reserve",
  };
  run("cargo", ["generate-lockfile", "--offline", "--manifest-path", request.manifestPath]);
  const lib = join(dir, "generated/src/lib.rs");
  const app = readFileSync(lib, "utf8");
  writeFileSync(lib, `
    macro_rules! guard {
      ($x:expr, $y:expr) => {{
        let in_stock = false;
        $x && !$y
      }}
    }
    pub fn can_reserve(in_stock: bool, already_reserved: bool) -> bool {
      guard!(in_stock, already_reserved)
    }
  `);
  await assert.rejects(proveExpanded({ ...request, function: "can_reserve" }),
    error => error.code === 2 && error.stderr.includes("differs from Cargo MIR") && !error.stdout);
  writeFileSync(lib, app + "\npub fn can_reserve(x: bool, y: bool) -> bool { x || y }\n");
  await assert.rejects(proveExpanded({ ...request, function: "reserve_online" }),
    error => error.code === 2 && error.stderr.includes("Rust compilation failed") && !error.stdout);
  console.log("Rejected macro hygiene drift and a function that needs external calls before proof.");
  const report = await proveExpanded({ ...request, noDefaultFeatures: true, features: ["prevent-duplicates"] });
  assert.equal(report.receipt.status, "selected_unit_verified");
  assert.deepEqual(report.receipt.scope.roots, ["can_reserve"]);
  assert.match(report.source, /fn can_reserve/);
  assert.match(report.mir, /^fn orders::can_reserve\(/);
  await assert.rejects(proveExpanded({ ...request, noDefaultFeatures: true }),
    error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed");
  const checkout = {
    ...request,
    manifestPath: join(dir, "checkout/Cargo.toml"),
    function: "accept",
    inlineScalar: true,
  };
  run("cargo", ["generate-lockfile", "--offline", "--manifest-path", checkout.manifestPath]);
  const linked = await proveExpanded(checkout);
  assert.equal(linked.inline_scalar, true);
  assert.equal(linked.equivalence.status, "verified");
  assert.match(linked.equivalence.harness, /subject::accept/);
  const caller = join(dir, "checkout/src/lib.rs");
  const source = readFileSync(caller, "utf8");
  writeFileSync(caller, source.replace("generated::orders::can_reserve(in_stock, duplicate)",
    "#[cfg(kani)] { return false; } generated::orders::can_reserve(in_stock, duplicate)"));
  await assert.rejects(proveExpanded(checkout), error => {
    const result = JSON.parse(error.stdout);
    return error.code === 1 && result.equivalence.status === "failed" && !result.receipt;
  });
  writeFileSync(caller, source);
  assert.match(linked.expanded_source, /generated::orders::can_reserve/);
  assert.match(linked.mir, /inlined generated::orders::can_reserve/);
  assert.deepEqual(linked.receipt.scope.roots, ["accept"]);
  assert.doesNotMatch(linked.source, /generated/);
  assert.match(linked.isolated_mir, /^fn accept/);
  const failed = error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed";
  await assert.rejects(proveExpanded({ ...checkout, noDefaultFeatures: true }), failed);
  const original = readFileSync(lib, "utf8");
  writeFileSync(lib, original.replace("policy::reservation_rule!();",
    "#[inline(never)] pub fn can_reserve(x: bool, y: bool) -> bool { x && !y }"));
  await assert.rejects(proveExpanded(checkout),
    error => error.code === 2 && error.stderr.includes("unsupported scalar MIR") && !error.stdout);
  writeFileSync(lib, original);
  const policy = join(dir, "policy/src/lib.rs");
  writeFileSync(policy, readFileSync(policy, "utf8").replace("!already_reserved", "already_reserved"));
  await assert.rejects(proveExpanded(request),
    error => error.code === 1 && JSON.parse(error.stdout).receipt.status === "proof_failed");
  await assert.rejects(proveExpanded(checkout), failed);
  console.log("Anneal proved the scalar checkout rule extracted across crates and rejected both dependency mutations.");
  console.log("Anneal proved the isolated macro output and rejected a disabled guard and a changed proc macro.");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
