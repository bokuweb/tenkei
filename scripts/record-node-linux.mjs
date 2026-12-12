#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, openSync,
  readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve, sep } from "node:path";
import { parseArgs } from "node:util";

const { values, positionals: [out, directory, entry, ...args] } = parseArgs({
  options: {
    network: { type: "boolean" }, disk: { type: "string" },
    "timeout-ms": { type: "string" }, "memory-mib": { type: "string", default: "768" },
  },
  allowPositionals: true,
});
if (!entry) {
  console.error("usage: record-node-linux.mjs NEW-DIR APP-DIR ENTRY [--network] [--disk RAW] [--memory-mib N] [--timeout-ms N] [-- ARGS...]");
  process.exit(2);
}
for (const key of ["memory-mib", "timeout-ms"]) {
  if (values[key] !== undefined && !/^[1-9][0-9]*$/.test(values[key])) {
    throw new Error(`Expected a positive integer for --${key}`);
  }
}
const app = realpathSync(directory);
const main = resolve(app, entry);
if (!main.startsWith(app + sep) || !realpathSync(main).startsWith(app + sep) || !statSync(main).isFile()) {
  throw new Error("Expected an entry file inside the application directory");
}
if (existsSync(out)) throw new Error("Recording directory already exists");

function extract(file, command, args) {
  const fd = openSync(file, "wx", 0o755);
  try {
    execFileSync(command, args, { stdio: ["ignore", fd, "inherit"] });
  } finally {
    closeSync(fd);
  }
}

const scratch = mkdtempSync(join(tmpdir(), "tenkei-node-"));
const inputs = join(scratch, "inputs");
function archive(url, digest, snapshot) {
  const file = join(scratch, basename(url));
  const local = process.env.TENKEI_NODE_ARCHIVES;
  if (local) {
    copyFileSync(join(local, basename(url)), file);
  } else {
    const download = source => execFileSync("curl", ["-fsSL", "--retry", "3", source, "-o", file], { stdio: "inherit" });
    try {
      download(url);
    } catch (error) {
      if (!snapshot) throw error;
      download("https://snapshot.debian.org/file/" + snapshot);
    }
  }
  if (createHash("sha256").update(readFileSync(file)).digest("hex") !== digest) {
    throw new Error("Archive checksum mismatch for " + basename(file));
  }
  return file;
}

function libraries(path, digest, snapshot, files) {
  const deb = archive("https://deb.debian.org/debian/pool/main/" + path, digest, snapshot);
  const data = deb + ".tar.xz";
  extract(data, "ar", ["p", deb, "data.tar.xz"]);
  for (const name of files) {
    const cpp = name === "libstdc++.so.6";
    const member = (cpp ? "./usr/" : "./") + "lib/x86_64-linux-gnu/" + name + (cpp ? ".0.30" : "");
    extract(join(inputs, "lib", name), "tar", ["-xJOf", data, member]);
  }
}

try {
  mkdirSync(join(inputs, "lib"), { recursive: true });
  cpSync(app, join(inputs, "app"), { recursive: true, verbatimSymlinks: true });
  mkdirSync(join(inputs, "args"));
  [main.slice(app.length + 1), ...args].forEach((arg, index) => {
    writeFileSync(join(inputs, "args", String(index)), arg);
  });
  const node = archive("https://registry.npmjs.org/node-linux-x64/-/node-linux-x64-24.24.0.tgz",
    "8a6cee38d46f52e673962ecf1c941e0a109dc083899f917d05f78ad0aa98e6a6");
  extract(join(inputs, "node"), "tar", ["-xzOf", node, "package/bin/node"]);
  libraries("g/glibc/libc6_2.36-9+deb12u14_amd64.deb",
    "ba4f88f73dbc3ae9055f3c20f4523bfdbaf1ad13ff95e258924f77d20b4fbedf",
    "c534c6c7f912b61ca26b7cf4082235a0343b8751",
    ["ld-linux-x86-64.so.2", "libc.so.6", "libdl.so.2", "libm.so.6", "libpthread.so.0", "librt.so.1"]);
  libraries("g/gcc-12/libgcc-s1_12.2.0-14+deb12u1_amd64.deb",
    "3016e62cb4b7cd8038822870601f5ed131befe942774d0f745622cc77d8a88f7",
    "c72798568b9086ecacf3d46e420c6d90b78ce50d", ["libgcc_s.so.1"]);
  libraries("g/gcc-12/libstdc++6_12.2.0-14+deb12u1_amd64.deb",
    "5cd3171216d4ab0fc911cfe9c35509bf2dd8f47761c43b7f6a4296701551a24d",
    "b1d2dc0cd7bcd57fa4b1ea6dd27a40384d45b937", ["libstdc++.so.6"]);
  const flags = Object.entries(values).flatMap(([key, value]) =>
    value === true ? ["--" + key] : ["--" + key, value]);
  execFileSync(join(import.meta.dirname, "record-linux.sh"),
    [out, join(import.meta.dirname, "../examples/io/node-init"), ...flags],
    { env: { ...process.env, TENKEI_INPUTS: inputs }, stdio: "inherit" });
} catch (error) {
  if (error.status === undefined) throw error;
  process.exitCode = error.status || 1;
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
