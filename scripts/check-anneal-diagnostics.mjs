import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { proveAnneal } from "../npm/anneal.ts";

process.chdir(join(import.meta.dirname, ".."));
execFileSync("cargo", ["build", "--locked", "--bin", "tenkei"], { stdio: "inherit" });
const tenkei = resolve(process.env.CARGO_TARGET_DIR ?? "target", "debug/tenkei");
const dir = mkdtempSync(join(tmpdir(), "tenkei-diagnostics-"));
try {
  const manifestPath = join(dir, "Cargo.toml");
  const proofDir = resolve("examples/anneal");
  const source = readFileSync(join(proofDir, "diagnostics.rs"), "utf8");
  const lib = join(dir, "src/lib.rs");
  mkdirSync(join(dir, "src"));
  writeFileSync(manifestPath, '[package]\nname = "stock"\nversion = "0.1.0"\nedition = "2021"\n');
  writeFileSync(lib, source);
  execFileSync("cargo", ["check", "--offline", "--manifest-path", manifestPath], { stdio: "inherit" });
  const excludeTrait = ["core::fmt::Display", "core::fmt::Debug", "core::error::Error"];
  const request = { manifestPath, proofDir, excludeTrait };
  const base = ["prove", "--manifest-path", manifestPath, "--proof-dir", proofDir, "--exclude-trait"];
  for (const flags of [["core::clone::Clone"], ["core::fmt::Debug", "--crate"],
    ["core::fmt::Debug", "--select", "can_reserve"], ["core::fmt::Debug", "--exclude-trait", "core::fmt::Debug"]]) {
    assert.throws(() => execFileSync(tenkei, [...base, ...flags], { stdio: "pipe" }),
      error => error.status === 2 && error.stdout.length === 0);
  }
  await assert.rejects(proveAnneal(request, { tenkei, wholeCrate: true }), /conflict/);
  await assert.rejects(proveAnneal({ ...request, select: "can_reserve" }, { tenkei }), /conflict/);
  await assert.rejects(proveAnneal({ manifestPath, proofDir }, { tenkei, wholeCrate: true }),
    error => error.code === 2 && JSON.parse(error.stdout).status === "unsupported");
  const receipt = await proveAnneal(request, { tenkei });
  assert.equal(receipt.status, "crate_verified");
  assert.deepEqual(receipt.scope.excluded_traits, [...excludeTrait].sort());
  assert.ok(receipt.excluded_items.some(item => item.excluded_by === "core::fmt::Debug"));
  assert.ok(receipt.excluded_items.some(item => item.excluded_by === "core::fmt::Display"));
  assert.ok(receipt.excluded_items.every(item => !item.selected));
  writeFileSync(lib, source.replace("can_reserve, true", "can_reserve, false"));
  await assert.rejects(proveAnneal(request, { tenkei }),
    error => error.code === 1 && JSON.parse(error.stdout).status === "proof_failed");
  console.log("Anneal verified the macro-generated rule with explicit diagnostic exclusions and rejected duplicate reservations.");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
