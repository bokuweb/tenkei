import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { readOracleConfig } from "./config.ts";
import type { OracleConfigBindings } from "./config.ts";

const directory = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });
const bindings: OracleConfigBindings = wasm;

test("Wasm reads replay config with a property registry and custom environment prefix", () => {
  const settings = { prefix: "TODO", registry: ["todo.unique_ids"], retired: ["OLD_SEED"] };
  assert.deepEqual(readOracleConfig(bindings, {
    TODO_SEED: "-7",
    TODO_PATH: "0:2:1",
    TODO_PROPERTY: "todo.unique_ids",
    TODO_UNIT: "generated",
    TODO_RUNS_MULTIPLIER: "3",
    TODO_CALIBRATION: "duplicate",
    TODO_REPLAY_WITNESS: "result.ndjson",
    TODO_REPLAY_WITNESS_MODE: "target",
    ORACLE_PATH: "irrelevant",
    OLD_SEED: undefined,
  }, settings), {
    selection: { kind: "replay", seed: -7, path: "0:2:1", property: "todo.unique_ids", unit: "generated" },
    multiplier: 3,
    calibration: "duplicate",
    witness: "result.ndjson",
    witness_mode: "target",
  });
  assert.deepEqual(readOracleConfig(bindings, { ORACLE_SEED: "42" }).selection, { kind: "broad", seed: 42 });
  assert.throws(() => readOracleConfig(bindings, { TODO_PATH: "0" }, settings), /TODO_PATH requires TODO_SEED/);
  assert.throws(() => readOracleConfig(bindings, {
    TODO_SEED: "7", TODO_PATH: "0", TODO_PROPERTY: "todo.unknown",
  }, settings), /unknown oracle property "todo.unknown"/);
  assert.throws(() => readOracleConfig(bindings, { OLD_SEED: "" }, settings), /retired oracle replay variables are set/);
});
