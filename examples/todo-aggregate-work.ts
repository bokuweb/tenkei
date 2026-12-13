import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

import type { Step } from "../ts/index.ts";
import { createAggregateWork, createMutationSwitch, runtimeRouteWork } from "../ts/mutation.ts";
import type { RuntimeEvidence } from "../ts/mutation.ts";
import { encodeObservationEvidence } from "../ts/observation.ts";
import type { ObservationRoute } from "../ts/observation.ts";
import { TodoApp } from "./todo.ts";

const directory = resolve(process.argv[2] ?? "target/tenkei-wasm");
const wasm = await import(pathToFileURL(resolve(directory, "tenkei.js")).href);
await wasm.default({ module_or_path: readFileSync(resolve(directory, "tenkei_bg.wasm")) });

const trace = new URL("../fixtures/todo-lifecycle.itf.json", import.meta.url);
const steps: Step[] = JSON.parse(wasm.parseTrace(readFileSync(trace, "utf8")));
const site = "todo.replay.redundant_comparisons";
const owners = [
  { law: "todo.replay.status", extra: 49_999 },
  { law: "todo.replay.state", extra: 50_000 },
];

function replay(owner: (typeof owners)[number], active?: string): RuntimeEvidence {
  const runtime = createMutationSwitch(wasm, active);
  const key: ObservationRoute = {
    law: owner.law,
    test: owner.law,
    route: { kind: "fixed_history", id: "todo-lifecycle" },
  };
  try {
    runtime.enableCallBudget(key);
    runtime.declare("todo.replay.comparison");
    if (runtime.choose(site, false, true)) {
      for (let index = 0; index < owner.extra; index++) {
        runtime.compareNumbers("todo.replay.comparison", "==", index, index);
      }
    }
    const app = new TodoApp();
    const actual = steps.map((step) => app.dispatch(step.command));
    const expected = steps.map((step) => step.expected);
    const mismatch = JSON.parse(wasm.compareObservations(JSON.stringify({ law: key.law, expected, actual })));
    if (mismatch) throw new Error(JSON.stringify(mismatch));
    return JSON.parse(runtime.evidence(encodeObservationEvidence(wasm, key, actual)));
  } finally {
    runtime.free();
  }
}

const baselines = owners.map((owner) => ({ owner, clean: replay(owner), repeat: replay(owner) }));
const maxima = baselines.map(({ clean, repeat }) =>
  [clean, repeat].map((capture) => Object.values(capture.sites).reduce(
    (total, { evaluations }) => total + BigInt(evaluations), 0n,
  )).reduce((max, calls) => calls > max ? calls : max, 0n),
);
const budget = createAggregateWork(wasm, maxima);
try {
  for (const { owner, clean, repeat } of baselines) {
    const active = replay(owner, site);
    const calls = runtimeRouteWork(wasm, site, [clean], [repeat], [active])
      .reduce((total, route) => total + route.calls, 0n);
    if (budget.charge(calls)) {
      console.log(JSON.stringify({
        law: owner.law, limit: String(budget.limit), counted: String(budget.counted),
      }));
      break;
    }
  }
  if (budget.counted !== 100_001n) throw new Error("The second Todo replay did not cross the aggregate limit");
} finally {
  budget.free();
}
