import { readFile } from "node:fs/promises";
import { load } from "./load.ts";

export * from "./browser.ts";

export function loadTenkei() {
  return load(() => readFile(new URL("../target/tenkei-wasm/tenkei_bg.wasm", import.meta.url)));
}
