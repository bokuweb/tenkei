import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createCampaign } from "../ts/campaign.ts";
import type { CampaignBindings, DriverFactory, ReplayArtifact, Result } from "../ts/campaign.ts";
import type { Json, OracleBindings, Step } from "../ts/index.ts";
import { createQuintModel } from "../ts/quint.ts";
import { decodeTodoCommand, TodoApp } from "./todo.ts";

type Bindings = CampaignBindings & OracleBindings & {
  default: (input: { module_or_path: Uint8Array }) => Promise<unknown>;
};

const law = "todo.unique_ids";
const duplicate = "duplicate.add";

function actions(commands: readonly Json[]): string[] | null {
  const result: string[] = [];
  for (const [step, raw] of commands.entries()) {
    let command;
    try {
      command = decodeTodoCommand(raw);
    } catch {
      return null;
    }
    if (step === 0) {
      if (command.tag !== "Start") return null;
      result.push("init");
      continue;
    }
    switch (command.tag) {
      case "Start":
        return null;
      case "Add":
        if (command.title.includes('"')) return null;
        result.push(`add({ id: ${command.id}, title: "${command.title}" })`);
        break;
      case "Toggle":
        result.push(`toggle(${command.id})`);
        break;
      case "Remove":
        result.push(`remove(${command.id})`);
        break;
    }
  }
  return result.length > 0 ? result : null;
}

function project(value: Json): { status: string } {
  if (value === null || typeof value !== "object" || Array.isArray(value) || typeof value.status !== "string") {
    throw new Error("Expected a Todo status");
  }
  return { status: value.status };
}

function factory(allowDuplicate: boolean): DriverFactory {
  return () => {
    const app = new TodoApp(allowDuplicate);
    return (command) => {
      const value = project(app.dispatch(command));
      return { value, reached: value.status === "duplicate" ? [duplicate] : [] };
    };
  };
}

function requireSuccess<T, E>(result: Result<T, E>): T {
  if (!result.ok) throw new Error(JSON.stringify(result.error));
  return result.value;
}

try {
  const [wasmDir, source, output, ...extra] = process.argv.slice(2);
  if (!wasmDir || !source || !output || extra.length > 0) {
    throw new Error("Usage: node examples/quint-campaign.ts <wasm-dir> <trace> <output> | <wasm-dir> --replay <artifact>");
  }
  const wasm: Bindings = await import(pathToFileURL(resolve(wasmDir, "tenkei.js")).href);
  await wasm.default({ module_or_path: await readFile(resolve(wasmDir, "tenkei_bg.wasm")) });
  const model = createQuintModel(wasm, {
    spec: fileURLToPath(new URL("../specs/todo.qnt", import.meta.url)),
    module: "todo",
    actions,
    checkpoints(steps) {
      const firstDuplicate = steps.findIndex(({ expected }) => project(expected).status === "duplicate");
      const step = Math.max(0, firstDuplicate);
      return [{ step, expected: project(steps[step].expected), name: firstDuplicate < 0 ? "start" : duplicate }];
    },
  });
  const mutant = createCampaign(wasm, model, factory(true));
  if (source === "--replay") {
    const artifact: ReplayArtifact = JSON.parse(await readFile(output, "utf8"));
    console.log(JSON.stringify(requireSuccess(await mutant.replay(artifact)).mismatch));
  } else {
    const steps: Step[] = JSON.parse(wasm.parseTrace(await readFile(source, "utf8")));
    const history = { id: "todo lifecycle", seed: null, commands: steps.map(({ command }) => command) };
    const baseline = createCampaign(wasm, model, factory(false));
    requireSuccess(await baseline.run(law, [history], { [duplicate]: 1 }));
    const artifact = requireSuccess(await mutant.shrink(law, history, 100));
    await writeFile(output, JSON.stringify(artifact, null, 2));
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
