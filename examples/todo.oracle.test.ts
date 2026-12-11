import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { oracleProperty, pass, violation } from "@tanstack/oracles";
import type { Mismatch, OracleBindings, Step } from "../ts/index.ts";
import { TodoApp } from "./todo.ts";

type Bindings = OracleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

const wasm = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const bindings: Bindings = await import(pathToFileURL(resolve(wasm, "tenkei.js")).href);
await bindings.default({ module_or_path: readFileSync(resolve(wasm, "tenkei_bg.wasm")) });
const source = readFileSync(new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url), "utf8");
const trace: Step[] = JSON.parse(bindings.parseTrace(source));

oracleProperty({
  id: "todo.unique_ids",
  law: {
    statement: "A duplicate Todo ID returns duplicate and preserves the Todo list.",
    authority: "specs/todo.qnt",
    limits: "A single Todo list and the checked-in Quint lifecycle.",
  },
  owns: ["examples/todo.ts"],
  histories: { enumerated: [trace], states: ["duplicate"] },
  label: () => "Quint lifecycle",
  model: (steps) => steps.map(({ expected }) => expected),
  driver: (steps, observe) => {
    const app = new TodoApp();
    for (const [index, { command }] of steps.entries()) {
      const actual = app.dispatch(command);
      observe(String(index), actual);
      if (actual && typeof actual === "object" && !Array.isArray(actual)
          && actual.status === "duplicate") {
        observe("reach", "duplicate");
      }
    }
  },
  check: (_steps, observations, expected) => {
    const actual = observations
      .filter(({ checkpoint }) => checkpoint !== "reach")
      .map(({ value }) => value);
    const mismatch: Mismatch | null = JSON.parse(bindings.compareObservations(
      JSON.stringify({ law: "todo.unique_ids", expected, actual }),
    ));
    if (!mismatch) return pass;
    return violation(String(mismatch.step), mismatch.path || "observation", mismatch.law, {
      expected: mismatch.expected,
      actual: mismatch.actual,
    });
  },
  calibrations: [{
    name: "accepting a duplicate ID",
    law: "todo.unique_ids",
    difference: "/status",
    history: { enumerated: 0 },
    corrupt: (observations) => observations.map((entry) => entry.checkpoint === "3"
      ? { ...entry, value: { status: "added", todos: [{ id: 1, title: "Write tests", done: true }] } }
      : entry),
  }],
});
