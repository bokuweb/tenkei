import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

process.chdir(join(import.meta.dirname, ".."));
const run = (program, args) => execFileSync(program, args, { stdio: "inherit" });
run("cargo", ["build", "--locked", "--bin", "tenkei"]);
const cli = resolve(process.env.CARGO_TARGET_DIR ?? "target", "debug/tenkei");
const work = mkdtempSync(join(tmpdir(), "tenkei-node-proof-"));
const trace = join(work, "inventory.itf.json");
const app = join(work, "app");
const bundle = join(work, "bundle");
try {
  run("node_modules/.bin/quint", ["test", "examples/apps/inventory.qnt", "--match=^orderTest$",
    "--seed=1", "--out-itf=" + trace]);
  const { states } = JSON.parse(readFileSync(trace, "utf8"));
  cpSync("examples/io/node", app, { recursive: true });
  writeFileSync(join(app, "order trace.json"), JSON.stringify(states.map(state => state.command)));
  run("rustc", ["--edition", "2024", "--target", "x86_64-unknown-linux-musl",
    "-C", "target-feature=-crt-static", "-C", "linker=rust-lld", "-C", "panic=abort",
    "--crate-type", "cdylib", "-O", "examples/io/addon.rs", "-o", join(app, "reserve.node")]);
  execFileSync(process.execPath, ["scripts/record-node-linux.mjs", bundle, app, "orders.cjs", "--", "order trace.json"],
    { stdio: "inherit", env: { ...process.env, TENKEI_BIN: cli } });
  const manifest = JSON.parse(readFileSync(join(bundle, "manifest.json"), "utf8"));
  assert.equal(manifest.memory_mib, 768);
  assert.equal(manifest.network, false);
  const text = readFileSync(join(bundle, "console.bin"), "utf8");
  const orders = text.split(/\r?\n/).filter(line => line.startsWith("order "));
  assert.deepEqual(orders, states.map(({ observation }) =>
    "order " + observation.remaining["#bigint"] + " " + observation.status));
  rmSync(app, { recursive: true });
  rmSync(trace);
  run(cli, ["io", "replay", bundle]);
  console.log(`VM replay matched ${orders.length} Quint observations with a Node Worker, shared memory and a native Rust addon.`);
} catch (error) {
  const consoleFile = join(bundle, "console.bin");
  if (existsSync(consoleFile)) console.error(readFileSync(consoleFile, "utf8").slice(-3000));
  throw error;
} finally {
  rmSync(work, { recursive: true, force: true });
}
