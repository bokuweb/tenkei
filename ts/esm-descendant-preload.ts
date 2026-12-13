import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { ESM_DESCENDANT_PRELOAD_ENV } from "./esm-descendant-environment.ts";

const plan = process.env[ESM_DESCENDANT_PRELOAD_ENV] === undefined
  ? undefined
  : (await import("./esm-descendant-plan.ts")).takeEsmDescendantPlan();
if (plan !== undefined) {
  const { installEsmInstrumentation } = await import("./esm-instrumentation.ts");
  const { beginAutomaticDescendantCounts, createRuntimeMutationSwitch } = await import("./observation-capture.ts");
  const wasm = await import(pathToFileURL(resolve(plan.wasmDirectory, "tenkei.js")).href);
  await wasm.default({ module_or_path: readFileSync(resolve(plan.wasmDirectory, "tenkei_bg.wasm")) });
  const runtime = createRuntimeMutationSwitch(wasm);
  let capture: ReturnType<typeof beginAutomaticDescendantCounts>;
  try {
    capture = beginAutomaticDescendantCounts(runtime);
    if (capture === undefined) throw new Error("ESM preload requires an authorized descendant launch");
    const counts = capture;
    const instrumentation = installEsmInstrumentation(runtime, plan.targets);
    process.once("exit", (code) => {
      try {
        if (code === 0) {
          instrumentation.requireLoaded();
          counts.complete();
        }
      } catch (error) {
        console.error(error instanceof Error ? error.message : error);
        process.exitCode = 1;
      } finally {
        counts.discard();
        instrumentation.close();
        runtime.free();
      }
    });
  } catch (error) {
    capture?.discard();
    runtime.free();
    throw error;
  }
}
