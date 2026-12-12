#!/usr/bin/env node
import { constants } from "node:fs";
import { copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { loadTenkei, replay } from "./dist/npm/node.js";
import { generateQuintTraces } from "./dist/ts/quint.js";

const usage = `Usage: tenkei init <new-directory>
       tenkei replay <law> <trace.itf.json> <driver.js>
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
  if (args.some(value => !value || value.startsWith("-"))) throw new Error(usage);
  if (command === "init" && args.length === 1) return init(args[0]);
  if ((command !== "replay" || args.length !== 3) && (command !== "check" || args.length !== 4)) {
    throw new Error(usage);
  }
  const [law, file] = args;
  const driver = args.at(-1);
  const source = command === "check"
    ? (await generateQuintTraces({ spec: file, test: args[2], timeoutMs: 60_000 }))[0]
    : await readFile(file, "utf8");
  const { default: drive } = await import(pathToFileURL(driver).href);
  if (typeof drive !== "function") throw new Error("The driver must export a default function");
  const { steps, mismatch } = await replay(await loadTenkei(), law, source, drive);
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
