import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { replay, replayCounterexample } from "../ts/index.ts";
import type { CounterexampleBindings, Driver, OracleBindings } from "../ts/index.ts";
import { TodoApp } from "./todo.ts";

type Bindings = OracleBindings & CounterexampleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

try {
  const [trace, wasmDir, mode, ...extra] = process.argv.slice(2);
  if (!trace || !wasmDir || extra.length > 0 || (mode !== undefined && mode !== "--allow-duplicate" && mode !== "--counterexample")) {
    throw new Error("Usage: node examples/replay.ts <trace> <wasm-dir> [--allow-duplicate|--counterexample]");
  }
  const bindings: Bindings = await import(pathToFileURL(resolve(wasmDir, "tenkei.js")).href);
  await bindings.default({ module_or_path: readFileSync(resolve(wasmDir, "tenkei_bg.wasm")) });

  const app = new TodoApp(mode === "--allow-duplicate");
  const source = readFileSync(trace, "utf8");
  const drive: Driver = (command) => app.dispatch(command);
  const law = "todo.unique_ids";
  const result = mode === "--counterexample"
    ? await replayCounterexample(bindings, law, source, drive, ["/command/value"])
    : await replay(bindings, law, source, drive);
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
