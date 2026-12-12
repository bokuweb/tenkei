import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { promisify } from "node:util";
import { build, preview } from "vite";

const chrome = process.env.CHROME_BIN ??
  (process.platform === "darwin" ? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" : "chromium");
const root = process.argv[2];
if (!root) throw new Error("Expected the directory of the installed npm smoke test");
await writeFile(resolve(root, "index.html"), `<!doctype html>
<output>pending</output>
<script type="module">
import { loadTenkei, replay } from "tenkei";
import { recordIO, replayIO } from "tenkei/io";
import drive from "./driver.js";
import source from "./stock.itf.json?raw";
const wasm = await loadTenkei();
let live = 0;
const run = io => replay(wasm, "stock.no_oversell", source, async command => {
  const bytes = await (await fetch("data:application/octet-stream,%00%FF")).arrayBuffer();
  if (new Uint8Array(bytes)[1] !== 255) throw Error("binary mismatch");
  return io.call("stock", command, () => { live++; return drive(command); });
});
const { tape } = await recordIO(run);
const result = await replayIO(JSON.parse(JSON.stringify(tape)), run);
if (live !== 3) throw Error("duplicate effects");
document.querySelector("output").textContent = JSON.stringify(result);
</script>`, { flag: "wx" });
const options = { root, logLevel: "error", configFile: false };
await build({ ...options, build: { target: "es2022" } });
const server = await preview({ ...options, preview: { host: "127.0.0.1", port: 0 } });
try {
  const url = server.resolvedUrls.local[0];
  const { stdout } = await promisify(execFile)(chrome, [
    "--headless", "--disable-background-networking", "--disable-sync", "--no-first-run",
    "--user-data-dir=" + resolve(root, "profile"), "--virtual-time-budget=10000", "--dump-dom", url,
  ], { timeout: 30_000 });
  assert.match(stdout, /<output>{"steps":2,"mismatch":null}<\/output>/, stdout);
  console.log("Chrome replayed the stock trace using the installed npm tarball.");
} finally {
  await server.close();
}
