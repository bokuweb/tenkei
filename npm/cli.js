#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import fs, { constants, realpathSync } from "node:fs";
import { copyFile, mkdir, mkdtemp, open, readFile, rm, writeFile } from "node:fs/promises";
import { isAbsolute, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath, pathToFileURL } from "node:url";
import { loadTenkei, replay, replayCounterexample } from "./dist/npm/node.js";
import { recordIO } from "./dist/ts/io.js";
import { recordNodeSession } from "./dist/ts/node-io.js";
import { defaultSettleTimeoutMs, describeException, recordingReplay, runHistory } from "./dist/npm/recording.js";
import { readOracleConfig } from "./dist/ts/config.js";
import { generateQuintTraces } from "./dist/ts/quint.js";

const replayUsage = "tenkei oracle-replay [--env-prefix <name>] [--expect-case <case.json> | --siblings <count> | --root] <test-file>";
const usage = `Usage: tenkei init <new-directory>
       tenkei verify-laws [--test file] [--manifest laws.json] [--strict] [--gaps] [--full] [--require check] [--json] [--report file] [--previous file]
       tenkei verify-laws --update [--test file]
       tenkei verify-laws --base revision [--approve digest] [--compare-only]
       tenkei conform <law> <driver> (--trace file... | --counterexample file | --spec file) [--reference file] [--view]
          [--test name | --step action --samples n --max-steps n --seed n --invariant name]
          [--main module --action name --action name --max-steps n --limit n]
       tenkei replay-case <case.json>
       tenkei promote <case.json>
       tenkei lint [--law-block] [--env-prefix <name>] [--implementation-module <path>]
          [--replay-witness-module <path>] [--test-package <package>=<framework>]
          [--non-test-package <package>] [--unknown-sources <report|test>] <file>...
       tenkei oracle-gaps [options]
       ${replayUsage}
       tenkei verify <spec.qnt> --invariant <name> --max-steps <n> [native verify options] (requires TENKEI_NATIVE)
       tenkei replay-counterexample [--unit-path <pointer>] <law> <verification.json> <driver.js>
       tenkei replay <law> <trace.itf.json> <driver.js>
       tenkei capture [--settle-timeout-ms N] <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei capture-node [--worker-memory] [--settle-timeout-ms N] <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei offline [--worker-memory] [--settle-timeout-ms N] <recording.json> <driver.js>
       tenkei check <law> <spec.qnt> <test> <driver.js>`;

async function init(directory) {
  const { version } = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  const test = "node --test stock.oracle.test.js";
  const manifest = {
    private: true,
    type: "module",
    scripts: {
      test,
      conform: "tenkei conform stock.no_oversell driver.js --trace stock.itf.json",
      replay: "tenkei replay stock.no_oversell stock.itf.json driver.js",
      "test:record": `TENKEI_RECORD_DIR=.tenkei/failures ${test}`,
      "test:rust": `TENKEI_RUST=run ${test}`,
      "test:quint": `TENKEI_QUINT=live ${test}`,
      "verify:model": "tenkei verify stock.qnt --invariant noOversell --step reserve --max-steps 3 --timeout-ms 120000",
      "verify:oracles": "tenkei verify-laws --strict --gaps",
      verify: "tenkei verify-laws --strict --full",
      prove: `TENKEI_RUST=prove ${test}`,
      lint: "tenkei lint driver.js stock.oracle.test.js",
      gaps: "tenkei oracle-gaps --package . --source driver.js --no-store --out gaps",
      "oracle:replay": "tenkei oracle-replay stock.oracle.test.js",
    },
    devDependencies: { tenkei: version },
  };
  await mkdir(directory);
  for (const file of ["stock.qnt", "stock.itf.json", "driver.js"]) {
    await copyFile(new URL(`./template/${file}`, import.meta.url), join(directory, file), constants.COPYFILE_EXCL);
  }
  await writeFile(join(directory, ".gitignore"), "node_modules/\ngaps/\n.tenkei/\n", { flag: "wx" });
  const proof = join(directory, "proof");
  await mkdir(proof);
  for (const file of ["lib.rs", "Spec.lean", "Proof.lean", "LICENSE-MIT", "request.json"]) {
    await copyFile(new URL(`../examples/anneal/${file}`, import.meta.url), join(proof, file), constants.COPYFILE_EXCL);
  }
  for (const file of ["stock.oracle.test.js", "stock.rs", "laws.json"]) {
    await copyFile(new URL(`./template/oracles/${file}`, import.meta.url), join(directory, file), constants.COPYFILE_EXCL);
  }
  await writeFile(join(directory, "package.json"), JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
  console.log(`Created ${directory}. Install Tenkei and run npm run verify:oracles.`);
}

function replayPrefix(fallback = "ORACLE") {
  const candidates = Object.keys(process.env)
    .filter(key => key.endsWith("_PROPERTY") && key !== "_PROPERTY")
    .map(key => key.slice(0, -"_PROPERTY".length))
    .filter(name => process.env[name + "_SEED"] !== undefined && process.env[name + "_PATH"] !== undefined);
  if (candidates.length > 1) {
    throw new Error(`Multiple replay prefixes (${candidates.join(", ")}). Select one with --env-prefix`);
  }
  return candidates[0] ?? fallback;
}

async function replayProperty(file, prefix = replayPrefix(), { expectedCase, siblings, root } = {}) {
  const wasm = await loadTenkei();
  const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) => key.startsWith(prefix + "_")));
  const { selection } = readOracleConfig(wasm, environment, { prefix });
  if (selection.kind !== "replay") throw new Error(`Set ${prefix}_PROPERTY, ${prefix}_SEED and ${prefix}_PATH for replay`);
  if (root) {
    if (process.env.TENKEI_REPLAY_SIBLINGS !== undefined || process.env.TENKEI_EXPECT_CASE !== undefined) {
      throw new Error("--root cannot be combined with TENKEI_REPLAY_SIBLINGS or TENKEI_EXPECT_CASE");
    }
    const parts = selection.path.split(":");
    if (selection.unit !== "random seed: generated" || parts.length < 2 || parts.some(n => Number(n) > 0xffffffff)) {
      throw new Error("--root requires a random seed: generated shrink path");
    }
    selection.path = parts[0];
  }
  if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`Replay requires an existing test file: ${file}`);
  }
  const directory = await mkdtemp(join(tmpdir(), "tenkei-replay-"));
  try {
    const events = join(directory, "events.jsonl");
    await writeFile(events, "");
    const env = { ...process.env, TENKEI_ORACLE_EVENTS: events, TENKEI_REPLAY_PREFIX: prefix };
    if (root) env[prefix + "_PATH"] = selection.path;
    if (expectedCase) env.TENKEI_EXPECT_CASE = resolve(expectedCase);
    if (siblings) env.TENKEI_REPLAY_SIBLINGS = siblings;
    const result = spawnSync(process.execPath, ["--test", resolve(file)], { stdio: "inherit", env });
    if (result.error) throw result.error;
    if (result.status !== 0) {
      process.exitCode = result.status ?? 2;
      return;
    }
    const records = (await readFile(events, "utf8")).split("\n").filter(Boolean).map(line => JSON.parse(line));
    const replay = records.find(event => event.kind === "replay" && event.id === selection.property && realpathSync(event.file) === realpathSync(file)
        && event.seed === selection.seed && event.path === selection.path
        && (!selection.unit || event.unit === selection.unit) && (!env.TENKEI_EXPECT_CASE || event.caseChecked));
    if (!replay || (env.TENKEI_REPLAY_SIBLINGS && !replay.replayRuns)) {
      throw new Error(`Replay never ran: ${selection.property} in ${file}, seed ${selection.seed}, path ${selection.path}`);
    }
    const detail = env.TENKEI_REPLAY_SIBLINGS ? ` (checked ${replay.replayRuns} histories)` : "";
    console.log(`Replayed ${selection.property} with seed ${selection.seed} and path ${selection.path}${detail}`);
    if (replay.nextPath) console.log(`Next candidate: ${prefix}_PATH=${replay.nextPath}`);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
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
  if (["verify-laws", "promote", "replay-case"].includes(command)) {
    const { verifyLaws } = await import("./dist/npm/verification.js");
    return verifyLaws(command, args, fileURLToPath(import.meta.url));
  }
  if (command === "conform") {
    const { conform } = await import("./dist/npm/conformance.js");
    return conform(args);
  }
  if (command === "verify") {
    const { TENKEI_NATIVE: native, ...env } = process.env;
    if (!native || !isAbsolute(native)) throw new Error("Set TENKEI_NATIVE to the absolute path of the native Tenkei binary");
    const result = spawnSync(native, ["verify", ...args], { stdio: "inherit", env });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 2;
    return;
  }
  if (command === "oracle-gaps" && ["start", "watch", "stop"].includes(args[0])) {
    const { runBackground } = await import("./dist/npm/gap-background.js");
    return runBackground(args, fileURLToPath(import.meta.url));
  }
  if (command === "lint") {
    const { runLint } = await import("./dist/npm/lint.js");
    return runLint(args);
  }
  if (command === "oracle-gaps") {
    const { runGaps } = await import("./dist/npm/gaps.js");
    return runGaps(args).catch(error => {
      // Test output quoted in the error must not read as a line of the run's stream.
      console.error((error instanceof Error ? error.message : String(error)).replace(/^oracle-gaps: /gm, "  $&"));
      console.error("oracle-gaps: done refused");
      process.exitCode = 2;
    });
  }
  if (command === "oracle-replay") {
    const vitest = args[0] === "--vitest";
    if (vitest) args.shift();
    if (args.length === 1 && args[0] === "--help") {
      console.log("Usage: " + (vitest
        ? "oracle-replay [--env-prefix <name>] [--config <path>] <test-file> [-t <pattern>] [Vitest options]"
        : replayUsage));
      return;
    }
    if (vitest || args.some(arg => arg === "-t" || arg === "--testNamePattern" || arg.startsWith("--testNamePattern="))) {
      const { replayVitest } = await import("./vitest-replay.js");
      return replayVitest(args, replayPrefix);
    }
    let prefix, mode;
    while (args[0]?.startsWith("--")) {
      const flag = args.shift();
      if (flag === "--root" && !mode) {
        mode = { root: true };
        continue;
      }
      const value = args.shift();
      if (!value || value.startsWith("--")) throw new Error(usage);
      if (flag === "--env-prefix" && !prefix) prefix = value;
      else if (flag === "--expect-case" && !mode) mode = { expectedCase: value };
      else if (flag === "--siblings" && !mode && /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value))) mode = { siblings: value };
      else throw new Error(usage);
    }
    if (args.length !== 1 || !args[0]) throw new Error(usage);
    return replayProperty(args[0], prefix, mode);
  }
  if (command === "init" && args[0] === "--oracles") args.shift();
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
  if (command === "init" && args.length === 1) return init(args[0]);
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
    const path = resolve(args[3]);
    const file = await open(path, "wx", 0o600);
    const { fstatSync, lstatSync, unlinkSync } = fs;
    const discard = () => {
      const owned = fstatSync(file.fd, { bigint: true });
      const current = lstatSync(path, { bigint: true, throwIfNoEntry: false });
      if (current?.dev === owned.dev && current.ino === owned.ino) unlinkSync(path);
    };
    process.once("exit", discard);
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
      discard();
      if (result instanceof CommandFailure) {
        console.error(describeException(result.step, result.error).message);
        console.error("Tenkei could not save the recording");
      }
      throw error;
    } finally {
      process.off("exit", discard);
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

function unfinished() {
  process.exitCode = 2;
  console.error("Tenkei did not finish before Node.js exited");
}

process.once("exit", unfinished);
main(process.argv.slice(2)).catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}).finally(() => process.off("exit", unfinished));
