import type {} from "vitest/config";
import { appendFileSync, readFileSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { isAbsolute, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createVitest, type TestSpecification, type Vitest } from "vitest/node";
import type { Patch } from "./gap-hook.ts";
import type { Failure } from "./gap-reporter.ts";
import { marker, type HostReply, type HostRequest } from "./gap-vitest-hosts.ts";

const [config, pool] = process.argv.slice(2);
const born = Date.now();
// The same module as the preload, so both write one log.
const observed = process.execArgv.some(arg => /gap-reads\.[jt]s$/.test(arg));
const reads = observed ? await import("./gap-reads.ts") : undefined;
let patch: Patch | undefined;
let patchFile = "";
const mutation = {
  name: "tenkei-mutation",
  enforce: "pre" as const,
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
    writeFileSync(patchFile + ".loaded", "");
    return patch.body;
  },
};

// Vitest would read a module from its cache on disk without asking the mutation plugin. Vitest 5 has the
// option at the top level and turns it on by default.
const uncached = { fsModuleCache: false, experimental: { fsModuleCache: false } };
let starting: Promise<Vitest> | undefined;
const start = () => createVitest("test", {
  config: config || undefined,
  // An undefined pool would replace the one in the config.
  ...(pool && { pool }),
  ...uncached, watch: false, maxWorkers: 1, coverage: { enabled: false },
  testTimeout: Number(process.env.TENKEI_ORACLE_TEST_TIMEOUT),
}, {
  plugins: [mutation, {
    name: "tenkei-projects",
    config(config) {
      for (const entry of config.test?.projects ?? []) {
        if (entry && typeof entry === "object" && !("then" in entry)) {
          entry.plugins = [mutation, ...entry.plugins ?? []];
          entry.test = { ...entry.test, ...uncached, experimental: { ...entry.test?.experimental, ...uncached.experimental } };
        }
      }
    },
  }],
});

const servers = (ctx: Vitest) => [...new Set([ctx.vite, ...ctx.projects.map(project => project.vite)])];
const graphs = (ctx: Vitest) => servers(ctx).flatMap(vite => Object.values(vite.environments).map(({ moduleGraph }) => moduleGraph));
const filesOf = (ctx: Vitest) => new Set(graphs(ctx).flatMap(graph => [...graph.fileToModulesMap.keys()]).filter(isAbsolute));
/** When a file last changed. Its modification time can be set back, this cannot. */
const changedAt = (file: string) => statSync(file, { throwIfNoEntry: false })?.ctimeMs ?? Infinity;
/** Whether a file is gone or was written since this process started. */
const touched = (file: string) => changedAt(file) >= born - 1000;

/** Whether a later run can trust this process. What one run leaves in it must not reach the next. */
let lasting = true;
/** Whether the run used the text that a module had before the run wrote it. */
let stale = false;
/** Whether globalSetup ran. */
let ready = false;
const specs = new Map<string, TestSpecification>();

async function run(ctx: Vitest, file: string, project: string) {
  const ordinary = process.env.TENKEI_ORDINARY === "true";
  const events = process.env.TENKEI_ORACLE_EVENTS!;
  const key = JSON.stringify([project, file]);
  let spec = specs.get(key);
  if (!spec) {
    const search = () => ctx.globTestSpecifications([file]);
    const selected = (await (reads ? reads.unlisted(search) : search()))
      .filter(spec => spec.project.name === project && realpathSync(spec.moduleId) === file);
    if (selected.length !== 1) throw new Error("Expected exactly one configured Vitest file for " + file);
    spec = selected[0];
    if (!spec.project.vite.config.plugins.some(plugin => plugin.name === mutation.name)) {
      throw new Error("This Vitest project does not load the mutation plugin. Use an inline project: " + project);
    }
    specs.set(key, spec);
  }
  // After the search, because this searches for every test file when nothing did before.
  if (!ready) await ctx.standalone();
  ready = true;
  // globalSetup, browsers and other pools keep state of their own between runs.
  if (!["threads", "forks"].includes(spec.pool) || ctx.projects.some(({ config }) => config.globalSetup.length)) lasting = false;
  const { config } = spec.project;
  const execArgv = config.execArgv;
  if (reads || patch) config.execArgv = [...execArgv, "--require", fileURLToPath(new URL("./gap-preload.js", import.meta.url))];
  let result;
  try {
    // The state lists every file that this process ran.
    ctx.state.filesMap.clear();
    ctx.state.idMap.clear();
    result = await ctx.runTestSpecifications([spec]);
  } finally {
    config.execArgv = execArgv;
  }
  if (reads) {
    if (!["threads", "forks"].includes(spec.pool)) reads.record("opaque", "pool " + spec.pool);
    for (const { config } of servers(ctx)) {
      for (const file of [config.configFile, ...config.configFileDependencies]) if (file) reads.record("module", resolve(file));
      // A test sees these variables in import.meta.env, which Vite copied here.
      for (const prefix of [config.envPrefix ?? []].flat()) reads.record("env", prefix + "*");
    }
    for (const file of filesOf(ctx)) reads.record("module", file);
    appendFileSync(process.env.TENKEI_READS!, JSON.stringify(["end", ""]) + "\n");
  }
  const timedOut = (error: { message?: string }) => /^(Test|Hook) timed out in [0-9.]+ms\./.test(error.message ?? "");
  for (const mod of result.testModules) {
    if (ordinary) {
      for (const test of mod.children.allTests()) {
        const outcome = test.result();
        if ("tenkeiOracle" in test.meta() || (outcome.state !== "passed" && outcome.state !== "failed")) continue;
        appendFileSync(events, JSON.stringify({
          ordinary: true, id: "vitest:" + test.id, law: test.fullName, kind: outcome.state,
          seed: Number(process.env.TENKEI_GAP_SEED), path: "0", checkpoint: test.fullName, difference: outcome.errors?.[0]?.message ?? "",
        }) + "\n");
      }
    }
    const suites = [mod, ...mod.children.allSuites()];
    const failed = [...mod.children.allTests("failed")];
    const fail = (failure: Failure) => appendFileSync(events + ".failures", JSON.stringify(failure) + "\n");
    for (const test of failed) {
      const unit = Reflect.get(test.meta(), "tenkeiOracle");
      fail({ test: test.fullName, message: test.result().errors?.[0]?.message ?? "", kind: ["calibration", "determinism", "reach"].includes(unit as string) ? "framework" : "test" });
    }
    for (const error of suites.flatMap(suite => suite.errors())) fail({ test: "", message: error.message ?? "", kind: "setup" });
    if (ordinary && !result.unhandledErrors.length && result.testModules.length === 1 &&
        failed.length && failed.every(test => !("tenkeiOracle" in test.meta())) &&
        suites.every(suite => !suite.errors().length)) {
      writeFileSync(events + ".ordinary", "");
    }
    if (failed.some(test => !("tenkeiOracle" in test.meta())) || suites.some(suite => suite.errors().length)) {
      writeFileSync(events + ".other", "");
    }
    if (suites.some(suite => suite.errors().some(timedOut)) ||
        failed.some(test => test.result().errors?.some(timedOut))) {
      writeFileSync(events + ".timeout", "");
      lasting = false;
    }
  }
  if (result.unhandledErrors.length) {
    writeFileSync(events + ".other", "");
    lasting = false;
  }
  return !result.unhandledErrors.length && result.testModules.length === 1 && result.testModules[0].state() === "passed";
}

async function serve({ env, file, project }: HostRequest, started: () => void) {
  for (const [name, value] of Object.entries(env)) {
    if (value === null) delete process.env[name];
    else process.env[name] = value;
  }
  const last = patch;
  patchFile = process.env.TENKEI_PATCH ?? "";
  patch = patchFile ? JSON.parse(readFileSync(patchFile, "utf8")) : undefined;
  // globalSetup runs the source in this process, not in a worker.
  if (process.env.TENKEI_REACH && !ready) await import("./gap-reach.ts");
  const first = !starting;
  const ctx = await (starting ??= start());
  if (!file) {
    const search = () => ctx.globTestSpecifications([]);
    const files = (await (reads ? reads.unlisted(search) : search()))
      .filter(spec => process.env.TENKEI_ORDINARY === "true" || /\.oracle(?:\.property)?\.test\.[cm]?[jt]sx?$/.test(spec.moduleId))
      .map(spec => ({ file: spec.moduleId, project: spec.project.name }));
    writeFileSync(process.env.TENKEI_TEST_LIST!, JSON.stringify(files));
  }
  // A reporter or another part of Vitest that loaded local code keeps it for the life of this process.
  if (first && [...filesOf(ctx)].some(file => !file.includes("/node_modules/"))) lasting = false;
  if (!file) return true;
  for (const source of [last?.file, patch?.file]) if (source) ctx.invalidateFile(source);
  // A test can write a module that it then imports.
  const transformed = new Map<string, number>();
  for (const file of filesOf(ctx)) {
    if (touched(file)) ctx.invalidateFile(file);
    else transformed.set(file, changedAt(file));
  }
  started();
  const passed = await run(ctx, file, project!);
  // The run that writes a module first can still get the text from before.
  if ([...transformed].some(([file, time]) => changedAt(file) !== time)) {
    stale = true;
    lasting = false;
  }
  if (servers(ctx).some(({ config }) => [config.configFile, ...config.configFileDependencies].some(file => file && touched(resolve(file))))) lasting = false;
  // Vitest starts the next run before the workers of the last one have ended. It has no public call that waits for them.
  const workers: { close?: () => Promise<void> } | undefined = Reflect.get(ctx, "pool");
  if (lasting && workers?.close) await workers.close();
  else {
    lasting = false;
    await ctx.close();
  }
  return passed;
}

const reply = (message: HostReply) => new Promise<void>(done => process.send!(message, () => done()));
const flush = (stream: NodeJS.WriteStream, text: string) => new Promise<void>(done => stream.write(text, () => done()));
process.on("message", async (request: HostRequest) => {
  let passed = false;
  let temporary: string | undefined;
  try {
    passed = await serve(request, () => void reply({ started: request.id }));
    // Workers of the forks pool read their modules from here. Not public, and without it those runs are never reused.
    const dir: unknown = Reflect.get(await starting!, "_tmpDir");
    if (typeof dir === "string") temporary = dir;
  } catch (error) {
    console.error(error);
    lasting = false;
  }
  await Promise.all([flush(process.stdout, marker(request.id)), flush(process.stderr, marker(request.id))]);
  await reply({ done: request.id, passed, reusable: lasting, stale, temporary });
});
process.on("disconnect", async () => {
  // A worker in an endless loop cannot end by itself.
  setTimeout(() => process.exit(), 3000).unref();
  await starting?.then(ctx => ctx.close()).catch(() => {});
  process.exit();
});
