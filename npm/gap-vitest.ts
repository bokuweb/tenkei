import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { createVitest } from "vitest/node";
import type { Patch } from "./gap-hook.ts";

const [config, pool, file] = process.argv.slice(2);
const path = process.env.TENKEI_PATCH;
const patch: Patch | undefined = path ? JSON.parse(readFileSync(path, "utf8")) : undefined;
const ctx = await createVitest("test", {
  config: config || undefined,
  pool: pool || undefined,
  watch: false, maxWorkers: 1, coverage: { enabled: false },
  testTimeout: Number(process.env.TENKEI_ORACLE_TEST_TIMEOUT),
}, {
  plugins: patch ? [{
    name: "tenkei-mutation",
    enforce: "pre",
    load(id) {
      if (id !== patch.file) return;
      writeFileSync(path + ".loaded", "");
      return patch.body;
    },
  }] : [],
});
try {
  if (ctx.config.projects) throw new Error("Select a single Vitest project for oracle-gaps");
  const specs = await ctx.globTestSpecifications(file ? [file] : []);
  if (!file) {
    const files = specs.map(spec => spec.moduleId).filter(name => /\.oracle(?:\.property)?\.test\.[cm]?[jt]sx?$/.test(name));
    writeFileSync(process.env.TENKEI_TEST_LIST!, JSON.stringify(files));
  } else {
    if (specs.length !== 1 || realpathSync(specs[0].moduleId) !== file) throw new Error("Expected exactly one configured Vitest file for " + file);
    const result = await ctx.start([file]);
    const timedOut = (error: { message?: string }) => /^(Test|Hook) timed out in [0-9.]+ms\./.test(error.message ?? "");
    for (const mod of result.testModules) {
      const suites = [mod, ...mod.children.allSuites()];
      const failed = [...mod.children.allTests("failed")];
      if (suites.some(suite => suite.errors().some(timedOut)) ||
          failed.some(test => test.result().errors?.some(timedOut))) {
        writeFileSync(process.env.TENKEI_ORACLE_EVENTS + ".timeout", "");
      }
    }
    if (result.unhandledErrors.length || result.testModules.length !== 1 || result.testModules[0].state() !== "passed") process.exitCode = 1;
  }
} finally {
  await ctx.close();
}
