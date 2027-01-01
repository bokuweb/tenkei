import { readFileSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

export type Patch = { file: string; body: string };

const path = process.env.TENKEI_PATCH!;
const patch: Patch = JSON.parse(readFileSync(path, "utf8"));

registerHooks({
  load(url, context, next) {
    if (!url.startsWith("file:") || fileURLToPath(url) !== patch.file) return next(url, context);
    const loaded = next(url, context);
    writeFileSync(path + ".loaded", "");
    return { ...loaded, source: patch.body };
  },
});
