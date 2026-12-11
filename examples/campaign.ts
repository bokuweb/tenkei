import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { createCampaign } from "../ts/campaign.ts";
import { withOracleClock } from "../ts/clock.ts";
import type { CampaignBindings, DriverFactory, History, Model, Result } from "../ts/campaign.ts";
import type { OracleBindings, Step } from "../ts/index.ts";
import { TodoApp } from "./todo.ts";

type Bindings = CampaignBindings & OracleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

const law = "todo.unique_ids";
const duplicate = "duplicate.add";

function statusOf(value: Step["expected"]) {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? value.status : null;
}

function newDriver(allowDuplicate: boolean): DriverFactory {
  return async () => {
    const app = new TodoApp(allowDuplicate);
    return async (command) => {
      await new Promise<void>((ready) => setTimeout(ready, 5));
      const value = app.dispatch(command);
      return { value, reached: statusOf(value) === "duplicate" ? [duplicate] : [] };
    };
  };
}

function requireSuccess<T, E>(result: Result<T, E>): T {
  if (!result.ok) throw new Error(JSON.stringify(result.error));
  return result.value;
}

try {
  const [tracePath, wasmDir, ...extra] = process.argv.slice(2);
  if (!tracePath || !wasmDir || extra.length > 0) {
    throw new Error("Usage: node examples/campaign.ts <trace> <wasm-dir>");
  }
  const bindings: Bindings = await import(pathToFileURL(resolve(wasmDir, "tenkei.js")).href);
  await bindings.default({ module_or_path: await readFile(resolve(wasmDir, "tenkei_bg.wasm")) });

  const steps: Step[] = JSON.parse(bindings.parseTrace(await readFile(tracePath, "utf8")));
  const history: History = { id: "todo lifecycle", commands: steps.map(({ command }) => command) };
  const expectedCommands = JSON.stringify(history.commands);
  const model: Model = (commands) => {
    if (JSON.stringify(commands) !== expectedCommands) return null;
    return steps.map(({ expected }, step) => ({
      step, name: statusOf(expected) === "duplicate" ? duplicate : "todo." + step, expected,
    }));
  };
  const campaign = createCampaign(bindings, model, newDriver(false));
  const run = requireSuccess(await withOracleClock(() =>
    campaign.run(law, [history], { [duplicate]: 1 }),
  ));
  requireSuccess(await withOracleClock(() => campaign.verifyDeterminism(law, history)));
  const { mismatch } = requireSuccess(await withOracleClock(() =>
    campaign.calibrate(law, history, { checkpoint: duplicate, path: "/status" }, newDriver(true)),
  ));
  requireSuccess(await withOracleClock(() =>
    campaign.calibrateTrace(law, history, { checkpoint: duplicate, path: "/status" }, (trace, plan) => {
      const step = plan.find(({ name }) => name === duplicate)?.step;
      if (step === undefined) return undefined;
      const observed = trace[step];
      if (observed === null || typeof observed !== "object" || Array.isArray(observed)) {
        return undefined;
      }
      return trace.map((value, index) => index === step ? { ...observed, status: "added" } : value);
    }),
  ));
  console.log(JSON.stringify({ run, mismatch }));
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
