/// <reference path="./assets.d.ts" />
import init, * as wasm from "../../target/tenkei-wasm/tenkei.js";
import itfUrl from "../../fixtures/todo-lifecycle.itf.json?url";
import { createCampaign } from "../../ts/campaign.ts";
import type { History } from "../../ts/campaign.ts";
import type { Json, Step } from "../../ts/index.ts";
import { TodoApp } from "../todo.ts";

const law = "todo.unique_ids";
const render = document.querySelector<HTMLOutputElement>("#result")!;
const tbody = document.querySelector<HTMLTableSectionElement>("#observations")!;
const buttons = [
  document.querySelector<HTMLButtonElement>("#normal")!,
  document.querySelector<HTMLButtonElement>("#fault")!,
];

function textField(value: Json | undefined, field: string): string {
  if (value === undefined) return "—";
  if (typeof value === "string") return value;
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    const child = value[field];
    if (typeof child === "string") return child;
  }
  return JSON.stringify(value);
}

function report(state: string, text: string) {
  render.dataset.state = state;
  render.textContent = text;
}

function rows(steps: Step[], actual: Json[], mismatch?: number) {
  const body = document.createDocumentFragment();
  for (const [index, { command, expected }] of steps.entries()) {
    const row = document.createElement("tr");
    if (index === mismatch) row.setAttribute("data-mismatch", "");
    for (const text of [String(index), textField(command, "tag"), textField(expected, "status"), textField(actual[index], "status")]) {
      const cell = document.createElement("td");
      cell.textContent = text;
      row.append(cell);
    }
    body.append(row);
  }
  tbody.replaceChildren(body);
}

try {
  const [response] = await Promise.all([fetch(itfUrl), init()]);
  if (!response.ok) throw new Error(`ITF の読み込みに失敗しました (${response.status})`);
  const steps: Step[] = JSON.parse(wasm.parseTrace(await response.text()));
  const history: History = { id: "todo lifecycle", commands: steps.map(({ command }) => command) };
  const expectedCommands = JSON.stringify(history.commands);

  async function run(fault: boolean) {
    buttons.forEach((button) => { button.disabled = true; });
    report("running", "照合中");
    const values: Json[] = [];
    try {
      const campaign = createCampaign(wasm, (commands) =>
        JSON.stringify(commands) === expectedCommands
          ? steps.map(({ expected }, index) => ({ step: index, name: `todo.${index}`, expected }))
          : null,
      () => {
        const app = new TodoApp(fault);
        return (command) => {
          const value = app.dispatch(command);
          values.push(value);
          return { value, reached: [] };
        };
      });
      const result = await campaign.evaluate(law, history);
      if (!result.ok) throw new Error(JSON.stringify(result.error));
      const mismatch = result.value.violation?.mismatch;
      rows(steps, values, mismatch?.step);
      if (mismatch) {
        report("violation", `手順 ${mismatch.step} ${mismatch.path} の不一致。期待 ${textField(mismatch.expected, "status")}、観測 ${textField(mismatch.actual, "status")}`);
      } else {
        report("pass", `${steps.length} 個のチェックポイントが一致しました。`);
      }
    } catch (error) {
      report("error", error instanceof Error ? error.message : String(error));
    } finally {
      buttons.forEach((button) => { button.disabled = false; });
    }
  }

  buttons[0].addEventListener("click", () => { void run(false); });
  buttons[1].addEventListener("click", () => { void run(true); });
  await run(new URLSearchParams(location.search).get("fault") === "duplicate");
} catch (error) {
  report("error", error instanceof Error ? error.message : String(error));
}
