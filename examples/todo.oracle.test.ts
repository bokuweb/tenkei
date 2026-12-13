import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { arbitrary as fc, differs, oracleProperty, pass, scheduleFrom } from "tenkei/oracles";
import type { Json, Mismatch, OracleBindings, Step } from "../ts/index.ts";
import { traceVerdict } from "../ts/oracles.ts";
import { TodoApp, TodoCommandError } from "./todo.ts";

type Bindings = OracleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

const wasm = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const bindings: Bindings = await import(pathToFileURL(resolve(wasm, "tenkei.js")).href);
await bindings.default({ module_or_path: readFileSync(resolve(wasm, "tenkei_bg.wasm")) });
const source = readFileSync(new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url), "utf8");
const trace: Step[] = JSON.parse(bindings.parseTrace(source));

function dispatch(app: TodoApp, command: Json, duplicate?: (present: boolean) => boolean): Json {
  try {
    return app.dispatch(command, duplicate);
  } catch (error) {
    return error instanceof TodoCommandError ? { error: error.kind, message: error.message } : { error: "unexpected" };
  }
}

oracleProperty({
  id: "todo.unique_ids",
  law: {
    statement: "A duplicate Todo ID returns duplicate and preserves the Todo list.",
    authority: "specs/todo.qnt",
    invariants: ["uniqueIds"],
    limits: "A single Todo list and the checked-in Quint lifecycle.",
  },
  owns: ["examples/todo.ts"],
  histories: { enumerated: [trace], states: ["duplicate"] },
  quintSteps: steps => steps,
  label: () => "Quint lifecycle",
  model: (steps) => steps.map(({ expected }) => expected),
  driver: (steps, observe) => {
    const app = new TodoApp();
    for (const [index, { command }] of steps.entries()) {
      const actual = dispatch(app, command);
      observe(String(index), actual);
      if (actual && typeof actual === "object" && !Array.isArray(actual)
          && actual.status === "duplicate") {
        observe("reach", "duplicate");
      }
    }
  },
  check: (_steps, observations, expected) =>
    traceVerdict(bindings, "todo.unique_ids", expected, observations),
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

type InvalidCommand = { input: Json; kind: "shape" | "payload" };

const invalid: InvalidCommand[] = [
  { input: null, kind: "shape" },
  { input: 42, kind: "shape" },
  { input: [], kind: "shape" },
  { input: {}, kind: "payload" },
  { input: { tag: "Start", value: [1] }, kind: "payload" },
  { input: { tag: "Start", value: "" }, kind: "payload" },
  { input: { tag: "Remove", value: "1" }, kind: "payload" },
  { input: { tag: "Toggle", value: 1.5 }, kind: "payload" },
  { input: { tag: "Edit", value: 1 }, kind: "payload" },
  { input: { tag: "Edit", value: { id: 1, title: "x" } }, kind: "payload" },
  { input: { tag: "Add", value: null }, kind: "payload" },
  { input: { tag: "Add", value: [] }, kind: "payload" },
  { input: { tag: "Add", value: { id: 2, title: 0 } }, kind: "payload" },
  { input: { tag: "Add", value: { id: 2.5, title: "x" } }, kind: "payload" },
  { input: { tag: "Add", value: { id: 2 ** 53, title: "x" } }, kind: "payload" },
];

oracleProperty({
  id: "todo.reject_invalid",
  law: {
    statement: "A malformed command reports its category and message and leaves the list untouched.",
    authority: "docs/tanstack-compatibility.md",
    limits: "JSON values at the TypeScript driver boundary.",
  },
  owns: ["examples/todo.ts"],
  histories: { enumerated: invalid },
  work: { ratio: 1 },
  label: ({ input }) => `reject ${JSON.stringify(input)}`,
  model: ({ kind }) => [
    { error: kind, message: kind === "shape" ? "Expected a Todo command" : "Invalid Todo command" },
    { status: "toggled", todos: [{ id: 1, title: "existing", done: true }] },
  ],
  driver: ({ input }, observe) => {
    const app = new TodoApp();
    dispatch(app, { tag: "Add", value: { id: 1, title: "existing" } });
    observe("reject", dispatch(app, input));
    observe("read", dispatch(app, { tag: "Toggle", value: 1 }));
  },
  check: (_, observations, expected) =>
    differs("reject", "todo.reject_invalid", observations[0]?.value, expected[0])
    ?? differs("read", "todo.reject_invalid", observations[1]?.value, expected[1])
    ?? pass,
  calibrations: [{
    name: "resetting the list on malformed input",
    law: "todo.reject_invalid",
    history: { enumerated: 0 },
    corrupt: entries => entries.map(entry => entry.checkpoint === "read"
      ? { ...entry, value: { status: "missing", todos: [] } }
      : entry),
  }],
});

oracleProperty({
  id: "todo.remove_target",
  law: {
    statement: "Removing one ID preserves the other entries and a repeated removal reports missing.",
    authority: "specs/todo.qnt",
    limits: "Two distinct IDs and two ordered removals from a fresh list.",
  },
  owns: ["examples/todo.ts"],
  histories: {
    arbitrary: fc.record({ first: fc.integer(), secondFirst: fc.boolean() }),
    runs: 20,
    fixedSeeds: [17],
    states: ["remove-first", "remove-second"],
    constructed: [
      { name: "insert in order", enters: ["remove-second"], build: h => ({ ...h, secondFirst: false }) },
      { name: "insert in reverse", enters: ["remove-first"], build: h => ({ ...h, secondFirst: true }) },
    ],
    fixed: [{ name: "retire zero", history: { first: -1, secondFirst: false } }],
  },
  model: ({ first, secondFirst }) => {
    const stay = { id: first, title: "stay", done: false };
    const remove = { id: first + 1, title: "remove", done: false };
    return {
      added: { status: "added", todos: secondFirst ? [remove, stay] : [stay, remove] },
      remove: { status: "removed", todos: [stay] },
      retry: { status: "missing", todos: [stay] },
    };
  },
  driver: async ({ first, secondFirst }, observe) => {
    const app = new TodoApp();
    const scheduler = scheduleFrom([secondFirst ? 1 : 0]);
    const writes: Json[] = [];
    const pending = ["stay", "remove"].map((title, index) =>
      scheduler.schedule({ id: first + index, title }, title).then(value => {
        writes.push(dispatch(app, { tag: "Add", value }));
      }),
    );
    await scheduler.waitIdle();
    await Promise.all(pending);
    const added = writes[1];
    observe("added", added);
    if (added && typeof added === "object" && !Array.isArray(added)
        && Array.isArray(added.todos) && added.todos.length === 2) {
      const head = added.todos[0];
      if (head && typeof head === "object" && !Array.isArray(head)) {
        observe("reach", head.id === first ? "remove-second" : "remove-first");
      }
    }
    observe("remove", dispatch(app, { tag: "Remove", value: first + 1 }));
    observe("retry", dispatch(app, { tag: "Remove", value: first + 1 }));
  },
  check: (_, observations, expected) => {
    const actual = Object.fromEntries(observations.map(entry => [entry.checkpoint, entry.value]));
    return differs("added", "todo.remove_target", actual.added, expected.added)
      ?? differs("remove", "todo.remove_target", actual.remove, expected.remove)
      ?? differs("retry", "todo.remove_target", actual.retry, expected.retry)
      ?? pass;
  },
  calibrations: [{
    name: "returning removed on retry",
    law: "todo.remove_target",
    history: { fixed: "retire zero" },
    corrupt: entries => entries.map(entry => entry.checkpoint === "retry"
      ? { ...entry, value: entries.find(event => event.checkpoint === "remove")?.value }
      : entry),
  }],
});

oracleProperty({
  id: "todo.duplicate_controls",
  law: {
    statement: "Both duplicate fault controls break the same Quint checkpoint as the CLI example.",
    authority: "examples/replay.ts and examples/todo-runtime.ts",
    limits: "Only the Todo lifecycle and the two explicit failure modes.",
  },
  owns: ["examples/todo.ts"],
  histories: { enumerated: ["allow duplicate", "skip duplicate check"] },
  label: mode => mode,
  model: () => ({ step: 3, path: "/status", expected: "duplicate", actual: "added" }),
  driver: (mode, observe) => {
    const app = new TodoApp(mode === "allow duplicate");
    const override = mode === "skip duplicate check" ? () => false : undefined;
    const actual = trace.map(({ command }) => dispatch(app, command, override));
    const expected = trace.map(step => step.expected);
    const mismatch: Mismatch | null = JSON.parse(bindings.compareObservations(
      JSON.stringify({ law: "todo.unique_ids", expected, actual }),
    ));
    observe("difference", mismatch);
  },
  check: (_, observations, expected) =>
    differs("difference", "todo.duplicate_controls", observations[0]?.value, {
      law: "todo.unique_ids", ...expected,
    }) ?? pass,
  calibrations: [{
    name: "a fault switch with no observable effect",
    law: "todo.duplicate_controls",
    history: { enumerated: 0 },
    corrupt: () => [{ checkpoint: "difference", value: null }],
  }],
});
