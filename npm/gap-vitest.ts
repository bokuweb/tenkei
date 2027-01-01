import type {} from "vitest/config";
import { appendFileSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { isAbsolute, resolve } from "node:path";
import { createVitest } from "vitest/node";
import type { Patch } from "./gap-hook.ts";

const [config, pool, file, project] = process.argv.slice(2);
const path = process.env.TENKEI_PATCH;
const patch: Patch | undefined = path ? JSON.parse(readFileSync(path, "utf8")) : undefined;
const ordinary = process.env.TENKEI_ORDINARY === "true";
if (patch && process.env.TENKEI_COUNT_WORK === "1") {
  const { loadTenkei } = await import("./node.ts");
  // Module initialization can precede the first instrumented law in this worker.
  patch.body = (await loadTenkei()).instrumentOracleWork(patch.file, patch.body)
    .replaceAll("__tenkeiGapEvaluation()", "globalThis.__tenkeiGapEvaluation?.()");
}
// globalSetup runs the source in this process, not in a worker.
if (process.env.TENKEI_REACH) await import("./gap-reach.ts");
// The same module as the preload, so both write one log.
const reads = process.env.TENKEI_READS ? await import("./gap-reads.ts") : undefined;
const preloads = [reads && "./gap-reads.js", process.env.TENKEI_REACH && "./gap-reach.js"].filter(name => name !== undefined && name !== "");
const mutation = {
  name: "tenkei-mutation",
  enforce: "pre" as const,
  config: () => preloads.length
    ? { test: { execArgv: preloads.flatMap(name => ["--import", new URL(name!, import.meta.url).href]) } } : undefined,
  resolveId(source: string) {
    reads?.record("want", source);
    return undefined;
  },
  transform(code: string) {
    // Vite can expand this in native code.
    if (reads && code.includes("import.meta.glob")) reads.record("opaque", "import.meta.glob");
    return undefined;
  },
  load(id: string) {
    if (!patch || id !== patch.file) return;
    writeFileSync(path + ".loaded", "");
    return patch.body;
  },
};
const ctx = await createVitest("test", {
  config: config || undefined,
  // An undefined pool would replace the one in the config.
  ...(pool && { pool }),
  watch: false, maxWorkers: 1, coverage: { enabled: false },
  testTimeout: Number(process.env.TENKEI_ORACLE_TEST_TIMEOUT),
}, {
  plugins: [mutation, {
    name: "tenkei-projects",
    config(config) {
      for (const entry of config.test?.projects ?? []) {
        if (entry && typeof entry === "object" && !("then" in entry)) {
          entry.plugins = [mutation, ...entry.plugins ?? []];
        }
      }
    },
  }],
});
try {
  const search = () => ctx.globTestSpecifications(file ? [file] : []);
  const specs = await (reads && file ? reads.unlisted(search) : search());
  if (!file) {
    const files = specs.filter(spec => ordinary || /\.oracle(?:\.property)?\.test\.[cm]?[jt]sx?$/.test(spec.moduleId))
      .map(spec => ({ file: spec.moduleId, project: spec.project.name }));
    writeFileSync(process.env.TENKEI_TEST_LIST!, JSON.stringify(files));
  } else {
    const selected = specs.filter(spec => spec.project.name === project && realpathSync(spec.moduleId) === file);
    if (selected.length !== 1) throw new Error("Expected exactly one configured Vitest file for " + file);
    if (!selected[0].project.vite.config.plugins.some(plugin => plugin.name === mutation.name)) {
      throw new Error("This Vitest project does not load the mutation plugin. Use an inline project: " + project);
    }
    await ctx.standalone();
    const result = await ctx.runTestSpecifications(selected);
    if (reads) {
      if (!["threads", "forks"].includes(selected[0].pool)) reads.record("opaque", "pool " + selected[0].pool);
      for (const { config, environments } of [ctx.vite, selected[0].project.vite]) {
        for (const file of [config.configFile, ...config.configFileDependencies]) if (file) reads.record("module", resolve(file));
        for (const { moduleGraph } of Object.values(environments)) {
          for (const { file } of moduleGraph.idToModuleMap.values()) if (file && isAbsolute(file)) reads.record("module", file);
        }
      }
      reads.record("end", "");
    }
    const timedOut = (error: { message?: string }) => /^(Test|Hook) timed out in [0-9.]+ms\./.test(error.message ?? "");
    for (const mod of result.testModules) {
      if (ordinary) {
        for (const test of mod.children.allTests()) {
          const outcome = test.result();
          if ("tenkeiOracle" in test.meta() || (outcome.state !== "passed" && outcome.state !== "failed")) continue;
          appendFileSync(process.env.TENKEI_ORACLE_EVENTS!, JSON.stringify({
            ordinary: true, id: "vitest:" + test.id, law: test.fullName, kind: outcome.state,
            seed: Number(process.env.TENKEI_GAP_SEED), path: "0", checkpoint: test.fullName, difference: outcome.errors?.[0]?.message ?? "",
          }) + "\n");
        }
      }
      const suites = [mod, ...mod.children.allSuites()];
      const failed = [...mod.children.allTests("failed")];
      if (ordinary && !result.unhandledErrors.length && result.testModules.length === 1 &&
          failed.length && failed.every(test => !("tenkeiOracle" in test.meta())) &&
          suites.every(suite => !suite.errors().length)) {
        writeFileSync(process.env.TENKEI_ORACLE_EVENTS + ".ordinary", "");
      }
      if (failed.some(test => !("tenkeiOracle" in test.meta())) || suites.some(suite => suite.errors().length)) {
        writeFileSync(process.env.TENKEI_ORACLE_EVENTS + ".other", "");
      }
      if (suites.some(suite => suite.errors().some(timedOut)) ||
          failed.some(test => test.result().errors?.some(timedOut))) {
        writeFileSync(process.env.TENKEI_ORACLE_EVENTS + ".timeout", "");
      }
    }
    if (result.unhandledErrors.length) writeFileSync(process.env.TENKEI_ORACLE_EVENTS + ".other", "");
    if (result.unhandledErrors.length || result.testModules.length !== 1 || result.testModules[0].state() !== "passed") process.exitCode = 1;
  }
} finally {
  await ctx.close();
}
