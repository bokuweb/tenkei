import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { after, test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
mkdirSync(join(root, "target"), { recursive: true });
const scratch = mkdtempSync(join(root, "target/package-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
const run = (cwd, command, args, env = process.env) =>
  execFileSync(command, args, { cwd, env, encoding: "utf8", timeout: 180000 });
const archive = join(scratch, run(root, "npm", ["pack", "--silent", "--ignore-scripts", "--pack-destination", scratch]).trim());
function project(name, ...specs) {
  const cwd = join(scratch, name);
  mkdirSync(cwd);
  writeFileSync(join(cwd, "package.json"), JSON.stringify({ name, private: true, type: "module" }));
  npm(cwd, "install", ...specs);
  return cwd;
}
function npm(cwd, command, ...specs) {
  run(cwd, "npm", [command, "--ignore-scripts", "--no-audit", "--no-fund", "--prefer-offline", ...specs]);
}

test("prunes each CommonJS build by that build's own imports", () => {
  const stage = join(scratch, "build");
  mkdirSync(stage);
  for (const name of ["src", "ts", "node_modules", "Cargo.lock", "Cargo.toml", "package.json", "skills"]) {
    symlinkSync(join(root, name), join(stage, name));
  }
  cpSync(join(root, "scripts"), join(stage, "scripts"), { recursive: true });
  cpSync(join(root, "npm"), join(stage, "npm"), { recursive: true });
  const dist = join(stage, "npm/dist");
  for (const stale of ["first.cjs", "second.cjs"]) {
    writeFileSync(join(dist, stale), "throw new Error('stale')");
    run(stage, "sh", ["scripts/build-npm.sh"], { ...process.env, CARGO_TARGET_DIR: join(root, "target") });
    assert.deepEqual(readdirSync(dist, { recursive: true }).filter(f => f.endsWith(".cjs")), ["npm/route.cjs"]);
  }
});

test("packs only loadable, reachable modules, and every export target", () => {
  const cwd = project("packed", archive, "fast-check@4.10.2", "vitest@4.1.12");
  const pkg = join(cwd, "node_modules/tenkei");
  const manifest = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8"));
  function check(value) {
    if (typeof value === "string") assert.ok(existsSync(join(pkg, value)), value);
    else Object.values(value).forEach(check);
  }
  check([manifest.exports, manifest.types, manifest.bin]);
  const patch = join(cwd, "patch.json");
  writeFileSync(patch, JSON.stringify({ file: join(cwd, "never.js"), body: "" }));
  run(pkg, process.execPath, ["--input-type=module", "-e", `
    import { createRequire } from "node:module";
    import { readdirSync } from "node:fs";
    import { resolve } from "node:path";
    import assert from "node:assert/strict";
    const require = createRequire(import.meta.url);
    require("tenkei/oracles/route");
    for (const file of readdirSync("npm/dist", {recursive:true})) {
      if (file.endsWith(".cjs")) assert.ok(require.cache[resolve("npm/dist",file)], file);
      if (file.endsWith(".js")) await import("./npm/dist/" + file);
    }
  `], { ...process.env, TENKEI_PATCH: patch });
});

test("installs with npm without exposing a compiler, preserving project commands", () => {
  const bare = project("bare", archive);
  for (const path of ["typescript", ".bin/tsc", ".bin/tsserver"]) {
    assert.equal(existsSync(join(bare, "node_modules", path)), false);
  }
  for (const version of ["5.4.5", "6.0.3"]) {
    const cwd = project("owned-" + version, "typescript@" + version);
    for (const args of [["install", archive], ["install"], ["ci"], ["uninstall", "tenkei"]]) {
      npm(cwd, ...args);
      for (const cmd of ["tsc", "tsserver"]) {
        assert.equal(readlinkSync(join(cwd, "node_modules/.bin", cmd)), "../typescript/bin/" + cmd);
      }
      assert.equal(run(cwd, process.execPath, ["node_modules/typescript/bin/tsc", "--version"]).trim(), "Version " + version);
    }
  }
});
