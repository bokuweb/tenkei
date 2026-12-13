import { readFileSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

export type Patch = { file: string; body: string };

const path = process.env.TENKEI_PATCH!;
const patch: Patch = JSON.parse(readFileSync(path, "utf8"));
if (process.env.TENKEI_COUNT_WORK === "1") {
  const { countEvaluation } = await import("./gap-work.ts");
  const { loadTenkei } = await import("./node.ts");
  await import("../ts/node-clock.ts");
  const wasm = await loadTenkei();
  patch.body = wasm.instrumentOracleWork(patch.file, patch.body);
  Object.defineProperty(globalThis, "__tenkeiGapEvaluation", { value: countEvaluation });
}

registerHooks({
  load(url, context, next) {
    if (!url.startsWith("file:") || fileURLToPath(url) !== patch.file) return next(url, context);
    const loaded = next(url, context);
    writeFileSync(path + ".loaded", "");
    return { ...loaded, source: patch.body };
  },
});
