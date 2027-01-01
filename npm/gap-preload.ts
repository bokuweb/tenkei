import * as nodeModule from "node:module";
import { fileURLToPath } from "node:url";

// Every process and thread that runs code under test loads this first, with --require, so that a worker
// whose code is a string has it too. A file that --require loads cannot wait for a promise.
const require = nodeModule.createRequire(import.meta.url);
const load = <T>(name: string): T => require(name + (import.meta.url.endsWith(".ts") ? ".ts" : ".js"));
const env = process.env;

// A test can start an older Node.
if ("registerHooks" in nodeModule) {
  const path = fileURLToPath(import.meta.url);
  const children = load<typeof import("./gap-children.ts")>("./gap-children");
  children.removeOption(path, env);
  // It wraps node:fs, so it loads before the others.
  const reads = env.TENKEI_READS ? load<typeof import("./gap-reads.ts")>("./gap-reads") : undefined;
  if (env.TENKEI_REACH) load("./gap-reach");
  if (env.TENKEI_PATCH) load("./gap-hook");
  children.followChildren(path, env, reads?.record);
}
