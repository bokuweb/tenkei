import { readFileSync, writeFileSync } from "node:fs";
import { isAbsolute, join, resolve } from "node:path";

import { readDescendantContext } from "./descendant-capture.ts";
import { ESM_DESCENDANT_PRELOAD_ENV } from "./esm-descendant-environment.ts";
import type { EsmInstrumentationTarget } from "./esm-instrumentation.ts";
import { withRuntimeDescendant } from "./observation-capture.ts";
import type { createRuntimeMutationSwitch } from "./observation-capture.ts";
import type { ObservationRoute } from "./observation.ts";

export type EsmDescendantPlan = {
  wasmDirectory: string;
  targets: readonly EsmInstrumentationTarget[];
};

const planFile = "esm-plan.json";
const preloadFlag = `--import=${new URL("./esm-descendant-preload.ts", import.meta.url).href}`;

export function withPreloadedEsmDescendant<T>(
  runtime: ReturnType<typeof createRuntimeMutationSwitch>,
  key: ObservationRoute,
  plan: EsmDescendantPlan,
  launch: (env: NodeJS.ProcessEnv, signal: AbortSignal, execArgv: readonly string[]) => T,
) {
  const absolutePlan: EsmDescendantPlan = {
    wasmDirectory: resolve(plan.wasmDirectory),
    targets: plan.targets.map(({ path, sites }) => ({ path: resolve(path), sites })),
  };
  return withRuntimeDescendant(runtime, key, (env, signal) => {
    const context = readDescendantContext(env);
    if (!context) throw new Error("Could not prepare an ESM descendant journal");
    writeFileSync(join(context.directory, planFile), JSON.stringify(absolutePlan), { flag: "wx", encoding: "utf8" });
    env[ESM_DESCENDANT_PRELOAD_ENV] = context.owner.token;
    const nodeOptionsKey = process.platform === "win32"
      ? Object.keys(env).find((name) => name.toUpperCase() === "NODE_OPTIONS") ?? "NODE_OPTIONS"
      : "NODE_OPTIONS";
    const nodeOptions = env[nodeOptionsKey]?.trimEnd();
    if (nodeOptions !== preloadFlag && !nodeOptions?.endsWith(` ${preloadFlag}`)) {
      env[nodeOptionsKey] = nodeOptions ? `${nodeOptions} ${preloadFlag}` : preloadFlag;
    }
    return launch(env, signal, [preloadFlag]);
  });
}

function validPlan(value: unknown): value is EsmDescendantPlan {
  if (!value || typeof value !== "object" || !("wasmDirectory" in value) ||
    typeof value.wasmDirectory !== "string" || !isAbsolute(value.wasmDirectory) ||
    !("targets" in value) || !Array.isArray(value.targets)) return false;
  return value.targets.every((target) => target !== null && typeof target === "object" &&
    typeof target.path === "string" && isAbsolute(target.path) && Array.isArray(target.sites) &&
    target.sites.every((site: unknown) => {
      if (!site || typeof site !== "object" || !("id" in site) || !("line" in site) || !("column" in site)) return false;
      return typeof site.id === "string" && site.id.length > 0 &&
        typeof site.line === "number" && Number.isSafeInteger(site.line) && site.line > 0 &&
        typeof site.column === "number" && Number.isSafeInteger(site.column) && site.column > 0;
    }));
}

export function takeEsmDescendantPlan(): EsmDescendantPlan | undefined {
  const marker = process.env[ESM_DESCENDANT_PRELOAD_ENV];
  if (marker === undefined) return undefined;
  delete process.env[ESM_DESCENDANT_PRELOAD_ENV];
  const context = readDescendantContext();
  if (!context || marker !== context.owner.token) throw new Error("Invalid ESM descendant launch");
  const source = readFileSync(join(context.directory, planFile), "utf8");
  const plan: unknown = JSON.parse(source);
  if (!validPlan(plan)) throw new Error("Invalid ESM descendant plan");
  writeFileSync(join(context.directory, "esm-started"), "", { flag: "wx" });
  return plan;
}
