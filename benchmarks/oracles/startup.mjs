import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

const entries = ["tenkei/oracles", "tenkei/oracles/core"];
const script = fileURLToPath(import.meta.url);

export function startup() {
  const measurements = {};
  function probe(entry, count = false) {
    return JSON.parse(execFileSync(process.execPath, [script, entry, ...(count ? ["count"] : [])], {
      cwd: new URL("../../", import.meta.url), timeout: 10_000, encoding: "utf8",
    }));
  }
  for (const entry of entries) measurements[entry] = { modules: probe(entry, true).modules, runs: [] };
  for (let n = 0; n < 6; n++) {
    for (const entry of n % 2 ? [...entries].reverse() : entries) {
      measurements[entry].runs.push(probe(entry));
    }
  }
  return measurements;
}

if (process.argv[1] === script) {
  const files = new Set();
  if (process.argv[3] === "count") {
    registerHooks({
      load(url, context, next) {
        if (url.startsWith("file:")) files.add(url);
        return next(url, context);
      },
    });
  }
  const instantiate = WebAssembly.instantiate;
  let wasmMs = 0;
  WebAssembly.instantiate = async (...args) => {
    const start = performance.now();
    const module = await instantiate(...args);
    wasmMs += performance.now() - start;
    return module;
  };
  const start = performance.now();
  const entry = process.argv[2] === entries[1] ? "oracle-core" : "oracles";
  const api = await import(new URL("../../npm/dist/npm/" + entry + ".js", import.meta.url));
  const importMs = performance.now() - start;
  assert.ok(wasmMs > 0);
  assert.equal(api.differs("value", "same", 0, 1).kind, "violation");
  assert.equal(typeof api.fastCheckCampaign, "function");
  console.log(JSON.stringify(files.size ? { modules: files.size } : { importMs, wasmMs }));
}
