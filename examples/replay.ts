import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { replay } from "../ts/index.ts";
import type { OracleBindings } from "../ts/index.ts";
import { TodoApp } from "./todo.ts";

type Bindings = OracleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

try {
  const [trace, wasmDir, fault, ...extra] = process.argv.slice(2);
  if (!trace || !wasmDir || extra.length > 0 || (fault !== undefined && fault !== "--allow-duplicate")) {
    throw new Error("Usage: node examples/replay.ts <trace> <wasm-dir> [--allow-duplicate]");
  }
  const bindings: Bindings = await import(pathToFileURL(resolve(wasmDir, "tenkei.js")).href);
  await bindings.default({ module_or_path: readFileSync(resolve(wasmDir, "tenkei_bg.wasm")) });

  const app = new TodoApp(fault === "--allow-duplicate");
  const result = await replay(bindings, "todo.unique_ids", readFileSync(trace, "utf8"),
    (command) => app.dispatch(command));
  if (result.mismatch) {
    console.error(JSON.stringify(result.mismatch));
    process.exitCode = 1;
  } else {
    console.log(`verified ${result.steps} steps (TypeScript + Wasm)`);
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
