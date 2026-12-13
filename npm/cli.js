#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { constants } from "node:fs";
import { copyFile, mkdir, open, readFile, unlink, writeFile } from "node:fs/promises";
import { isAbsolute, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { loadTenkei, replay, replayCounterexample } from "./dist/npm/node.js";
import { recordIO } from "./dist/ts/io.js";
import { recordNodeSession } from "./dist/ts/node-io.js";
import { defaultSettleTimeoutMs, describeException, recordingReplay, runHistory } from "./dist/npm/recording.js";
import { generateQuintTraces } from "./dist/ts/quint.js";

const usage = `Usage: tenkei init [--oracles] <new-directory>
       tenkei oracle-gaps [options]
       tenkei oracle-replay [options] <test-file>
       tenkei verify <spec.qnt> --invariant <name> --max-steps <n> [native verify options] (requires TENKEI_NATIVE)
       tenkei replay-counterexample [--unit-path <pointer>] <law> <verification.json> <driver.js>
       tenkei replay <law> <trace.itf.json> <driver.js>
       tenkei capture [--settle-timeout-ms N] <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei capture-node [--worker-memory] [--settle-timeout-ms N] <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei offline [--worker-memory] [--settle-timeout-ms N] <recording.json> <driver.js>
       tenkei check <law> <spec.qnt> <test> <driver.js>`;

async function init(directory, oracles) {
  const { version, devDependencies } = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  const manifest = {
    private: true,
    type: "module",
    scripts: {
      test: "tenkei check stock.no_oversell stock.qnt reserveTest driver.js",
      replay: "tenkei replay stock.no_oversell stock.itf.json driver.js",
    },
    devDependencies: { tenkei: version },
  };
  await mkdir(directory);
  for (const file of ["stock.qnt", "stock.itf.json", "driver.js"]) {
    await copyFile(new URL(`./template/${file}`, import.meta.url), join(directory, file), constants.COPYFILE_EXCL);
  }
  if (oracles) {
    await writeFile(join(directory, ".gitignore"), "node_modules/\ngaps/\n.tenkei/\n", { flag: "wx" });
    const proof = join(directory, "proof");
    await mkdir(proof);
    for (const file of ["lib.rs", "Spec.lean", "Proof.lean", "LICENSE-MIT", "request.json"]) {
      await copyFile(new URL(`../examples/anneal/${file}`, import.meta.url), join(proof, file), constants.COPYFILE_EXCL);
    }
    for (const file of ["stock.oracle.test.js", "stock.rs", "eslint.config.js", "laws.json", "verify-oracles.js"]) {
      await copyFile(new URL(`./template/oracles/${file}`, import.meta.url), join(directory, file), constants.COPYFILE_EXCL);
    }
    for (const name of ["@tanstack/oracles", "@tanstack/eslint-plugin-oracles", "@informalsystems/quint",
      "eslint", "fast-check", "typescript", "vitest"]) {
      manifest.devDependencies[name] = devDependencies[name];
    }
    Object.assign(manifest.scripts, {
      test: "vitest run stock.oracle.test.js",
      "test:record": "TENKEI_RECORD_DIR=.tenkei/failures vitest run stock.oracle.test.js",
      "test:rust": "TENKEI_RUST=run vitest run stock.oracle.test.js",
      "verify:model": "tenkei verify stock.qnt --invariant noOversell --step reserve --max-steps 3 --timeout-ms 120000",
      "verify:oracles": "node verify-oracles.js",
      verify: "node verify-oracles.js --full",
      prove: "TENKEI_RUST=prove vitest run stock.oracle.test.js",
      lint: "eslint driver.js stock.oracle.test.js",
      gaps: "tenkei oracle-gaps --package . --source driver.js --contexts 1 --no-store --out gaps",
      "oracle:replay": "tenkei oracle-replay stock.oracle.test.js",
    });
  }
  await writeFile(join(directory, "package.json"), JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
  if (oracles) return console.log(`Created ${directory}. Install dependencies and run npm run verify:oracles. Set TENKEI_NATIVE to the native binary for npm run verify:model.`);
  console.log(`Created ${directory}. Install Tenkei there and run npm run replay. To regenerate the trace, install Quint 0.33.1 and run npm test.`);
}

class CommandFailure {
  constructor(step, error) {
    this.step = step;
    this.error = error;
  }
}

async function captureCommands(wasm, law, source, drive) {
  let step = 0;
  async function command(input) {
    try {
      const value = await drive(input);
      step++;
      return value;
    } catch (error) {
      throw new CommandFailure(step, error);
    }
  }
  try {
    return await replay(wasm, law, source, command);
  } catch (error) {
    if (error instanceof CommandFailure) return error;
    throw error;
  }
}

async function main([command, ...args]) {
  if (command === "--help" || command === "-h") return console.log(usage);
  if (command === "verify") {
    const { TENKEI_NATIVE: native, ...env } = process.env;
    if (!native || !isAbsolute(native)) throw new Error("Set TENKEI_NATIVE to the absolute path of the native Tenkei binary");
    const result = spawnSync(native, ["verify", ...args], { stdio: "inherit", env });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 2;
    return;
  }
  if (command === "oracle-gaps" || command === "oracle-replay") {
    let manifest;
    try {
      manifest = new URL(import.meta.resolve("@tanstack/oracles/package.json"));
    } catch {
      throw new Error("Install @tanstack/oracles@0.0.7, vitest@4 and fast-check@4 to run " + command);
    }
    const { bin } = JSON.parse(await readFile(manifest, "utf8"));
    const cli = fileURLToPath(new URL(bin[command], manifest));
    const result = spawnSync(process.execPath, [cli, ...args], { stdio: "inherit" });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
    return;
  }
  const oracles = command === "init" && args[0] === "--oracles";
  if (oracles) args.shift();
  const options = { settleTimeoutMs: defaultSettleTimeoutMs };
  if (["capture", "capture-node", "offline"].includes(command)) {
    while (args[0]?.startsWith("--")) {
      const flag = args.shift();
      if (flag === "--worker-memory" && command !== "capture" && !options.workerMemory) {
        options.workerMemory = "messages";
      } else if (flag === "--settle-timeout-ms" && /^[1-9][0-9]*$/.test(args[0])) {
        options.settleTimeoutMs = Number(args.shift());
      } else throw new Error(usage);
    }
  }
  const unitPaths = [];
  if (command === "replay-counterexample") {
    while (args[0] === "--unit-path") {
      args.shift();
      if (!args[0]?.startsWith("/")) throw new Error(usage);
      unitPaths.push(args.shift());
    }
  }
  if (args.some(value => !value || value.startsWith("-"))) throw new Error(usage);
  if (command === "init" && args.length === 1) return init(args[0], oracles);
  const count = { replay: 3, "replay-counterexample": 3, check: 4, capture: 4, "capture-node": 4, offline: 2 };
  if (!Object.hasOwn(count, command) || args.length !== count[command]) throw new Error(usage);
  const offline = command === "offline";
  const saved = offline ? JSON.parse(await readFile(args[0], "utf8")) : undefined;
  const node = command === "capture-node";
  const capture = command === "capture" || node;
  if (offline && options.workerMemory && saved?.version !== 2) throw new Error(usage);
  const playback = offline && recordingReplay(saved);
  const law = offline ? saved.law : args[0];
  const source = offline ? saved.trace : command === "check"
    ? (await generateQuintTraces({ spec: args[1], test: args[2], timeoutMs: 60_000 }))[0]
    : await readFile(args[1], "utf8");
  let counterexample;
  if (command === "replay-counterexample") {
    const report = JSON.parse(source);
    if (report?.status !== "violated" || !Array.isArray(report.counterexample?.states)) {
      throw new Error("Expected a violated Quint report with a counterexample");
    }
    counterexample = JSON.stringify(report.counterexample);
  }
  const driver = capture ? args[2] : args.at(-1);
  const wasm = await loadTenkei();
  const generated = saved?.failure && saved.failure.source !== "itf";
  const run = async io => {
    const module = await import(pathToFileURL(driver).href);
    const factory = generated && typeof module.createDriver === "function";
    const drive = factory ? await module.createDriver(io) : module.default;
    if (typeof drive !== "function") throw new Error("Expected a driver function");
    const apply = io && !factory ? command => drive(command, io) : drive;
    if (generated) {
      const result = await runHistory(wasm, law, JSON.parse(wasm.parseTrace(source)), () => apply);
      if ("error" in result) throw result.error;
      return result;
    }
    if (counterexample) return replayCounterexample(wasm, law, counterexample, apply, unitPaths);
    if (!capture) return replay(wasm, law, source, apply);
    return captureCommands(wasm, law, source, apply);
  };
  let result;
  if (capture) {
    const file = await open(args[3], "wx", 0o600);
    try {
      const { value, tape } = node
        ? await recordNodeSession(run, options, (prior, error) =>
          prior instanceof CommandFailure ? prior : new CommandFailure("callback", error))
        : await recordIO(run, options);
      result = value;
      const failure = value instanceof CommandFailure
        ? { source: "itf", exception: describeException(value.step, value.error) }
        : undefined;
      await file.writeFile(JSON.stringify({ version: tape.version, law, trace: source, tape, failure }));
    } catch (error) {
      await unlink(args[3]);
      if (result instanceof CommandFailure) {
        console.error(describeException(result.step, result.error).message);
        console.error("Tenkei could not save the recording");
      }
      throw error;
    } finally {
      await file.close();
    }
    if (result instanceof CommandFailure) throw result.error;
  } else {
    result = playback ? await playback(saved.tape, run, options) : await run();
  }
  const { steps, mismatch } = result;
  if (mismatch) {
    console.error(JSON.stringify(mismatch));
    process.exitCode = 1;
  } else if (counterexample) {
    console.log(`driver matched ${steps} steps (${law}). The Quint invariant remains violated.`);
  } else {
    console.log(`verified ${steps} steps (${law})`);
  }
}

main(process.argv.slice(2)).catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
});
