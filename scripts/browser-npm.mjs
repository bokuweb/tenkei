import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { build, preview } from "vite";
import { browserResult } from "./browser-result.mjs";

const root = process.argv[2];
if (!root) throw new Error("Expected the directory of the installed npm smoke test");
await writeFile(resolve(root, "index.html"), `<!doctype html>
<output>pending</output>
<script type="module">
import { checkConformance, loadTenkei, replay } from "tenkei";
import { recordIO, replayIO } from "tenkei/io";
import drive from "./driver.js";
import source from "./stock.itf.json?raw";
const output = document.querySelector("output");
try {
  const wasm = await loadTenkei();
  const saved = JSON.parse(wasm.parseRegressionCase(JSON.stringify({
    version: 1, property: "stock", file: "stock.oracle.test.js", original: ["start", "reserve", "reserve"],
    reduced: ["start", "reserve", "reserve"], witness: { law: "stock", checkpoint: "2", difference: "/accepted" },
  })));
  const responses = saved.reduced.map(command => drive(command));
  if (!responses[1].accepted || responses[2].accepted) throw Error("Regressed on the saved reservation");
  const coverage = await checkConformance(wasm, {
    law: "stock", histories: [JSON.parse(wasm.parseTrace(source))], createDriver: () => drive,
  });
  if (coverage.transitions.matched !== 2 || coverage.states.matched !== 3) throw Error("Missing stock transitions");
  let live = 0;
  const run = io => replay(wasm, "stock.no_oversell", source, async command => {
    const bytes = await (await fetch("data:application/octet-stream,%00%FF")).arrayBuffer();
    if (new Uint8Array(bytes)[1] !== 255) throw Error("binary mismatch");
    return io.call("stock", command, () => { live++; return drive(command); });
  });
  const { tape } = await recordIO(run);
  const result = await replayIO(JSON.parse(JSON.stringify(tape)), run);
  if (live !== 3) throw Error("duplicate effects");
  output.textContent = JSON.stringify(result);
} catch (error) {
  output.textContent = String(error);
}
await fetch("/tenkei-result?value=" + encodeURIComponent(output.textContent));
</script>`, { flag: "wx" });
const options = { root, logLevel: "error", configFile: false };
await build({ ...options, build: { target: "es2022" } });
const server = await preview({ ...options, preview: { host: "127.0.0.1", port: 0 } });
try {
  const url = server.resolvedUrls.local[0];
  const result = await browserResult(server.httpServer, resolve(root, "profile"), url);
  assert.equal(result, '{"steps":2,"mismatch":null}');
  console.log("Chrome replayed the stock trace using the installed npm tarball.");
} finally {
  await server.close();
}
