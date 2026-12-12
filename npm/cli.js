#!/usr/bin/env node
import { constants } from "node:fs";
import { copyFile, mkdir, open, readFile, unlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei, replay } from "./dist/npm/node.js";
import { recordIO } from "./dist/ts/io.js";
import { recordNodeIO } from "./dist/ts/node-io.js";
import { recordingReplay } from "./dist/npm/recording.js";
import { generateQuintTraces } from "./dist/ts/quint.js";

const usage = `Usage: tenkei init <new-directory>
       tenkei replay <law> <trace.itf.json> <driver.js>
       tenkei capture <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei capture-node [--worker-memory] <law> <trace.itf.json> <driver.js> <new-recording.json>
       tenkei offline [--worker-memory] <recording.json> <driver.js>
       tenkei check <law> <spec.qnt> <test> <driver.js>`;

async function init(directory) {
  const { version } = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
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
  await writeFile(join(directory, "package.json"), JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
  console.log(`Created ${directory}. Install Tenkei there and run npm run replay. To regenerate the trace, install Quint 0.33.1 and run npm test.`);
}

async function main([command, ...args]) {
  if (command === "--help" || command === "-h") return console.log(usage);
  const options = {};
  if ((command === "capture-node" || command === "offline") && args[0] === "--worker-memory") {
    args.shift();
    options.workerMemory = "messages";
  }
  if (args.some(value => !value || value.startsWith("-"))) throw new Error(usage);
  if (command === "init" && args.length === 1) return init(args[0]);
  const count = { replay: 3, check: 4, capture: 4, "capture-node": 4, offline: 2 };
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
  const driver = capture ? args[2] : args.at(-1);
  const wasm = await loadTenkei();
  const run = async io => {
    const { default: drive } = await import(pathToFileURL(driver).href);
    if (typeof drive !== "function") throw new Error("The driver must export a default function");
    return replay(wasm, law, source, io ? command => drive(command, io) : drive);
  };
  let result;
  if (capture) {
    const file = await open(args[3], "wx", 0o600);
    try {
      const { value, tape } = await (node ? recordNodeIO(run, options) : recordIO(run));
      await file.writeFile(JSON.stringify({ version: tape.version, law, trace: source, tape }));
      result = value;
    } catch (error) {
      await unlink(args[3]);
      throw error;
    } finally {
      await file.close();
    }
  } else {
    result = playback ? await playback(saved.tape, run, options) : await run();
  }
  const { steps, mismatch } = result;
  if (mismatch) {
    console.error(JSON.stringify(mismatch));
    process.exitCode = 1;
  } else {
    console.log(`verified ${steps} steps (${law})`);
  }
}

main(process.argv.slice(2)).catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
});
