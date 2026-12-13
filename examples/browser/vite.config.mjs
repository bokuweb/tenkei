import { realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const root = fileURLToPath(new URL("../../", import.meta.url));
const wasmDirectory = realpathSync(new URL("../../target/tenkei-wasm", import.meta.url));

export default defineConfig({
  server: {
    fs: { allow: [root, wasmDirectory] },
  },
});
