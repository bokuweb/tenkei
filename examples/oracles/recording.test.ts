import { execFile } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { expect, test } from "vitest";
import { once } from "node:events";
import threads from "node:worker_threads";
import { quintChecks, recordNodeIO } from "tenkei/oracles";
import type { Json } from "tenkei";

test("a CLI recording supplies the Quint model and offline driver effects", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-capture-"));
  try {
    const cli = resolve("npm/cli.js");
    const file = join(dir, "trace.json");
    const driver = join(dir, "driver.mjs");
    await writeFile(driver, `
      let n = 1;
      export default (command, io) => io.call("reserve", command, () => {
        const accepted = command === "start" || n > 0;
        if (accepted && command !== "start") n--;
        return { accepted, remaining: n };
      });
    `);
    const id = "stock.no_oversell";
    await promisify(execFile)(process.execPath, [
      cli, "capture", id, "npm/template/stock.itf.json", driver, file,
    ]);
    const recording = JSON.parse(await readFile(file, "utf8"));
    await rm(driver);
    let writes = 0;
    const { checks } = await quintChecks({
      id, recording,
      createDriver: io => command => io.call<Json>("reserve", command, () => {
        writes++;
        throw Error("unavailable");
      }),
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    const observations: { checkpoint: string; value: unknown }[] = [];
    await checks.driver(plan, (checkpoint, value) => observations.push({ checkpoint, value }));
    expect(writes).toBe(0);
    const expected = checks.model(plan, observations);
    expect(checks.check(plan, observations, expected).kind).toBe("pass");
    observations[2].value = { accepted: true, remaining: 0 };
    expect(checks.check(plan, observations, expected)).toMatchObject({ kind: "violation", checkpoint: "2" });
    await expect(quintChecks({
      id: "other", recording, createDriver: () => (value: Json) => value,
    })).rejects.toThrow("requested law");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("quintChecks replays unmodified filesystem calls from a Node CLI recording", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-file-"));
  try {
    const file = join(dir, "history.json");
    const driver = join(dir, "driver.mjs");
    const input = join(dir, "data.json");
    const id = "stock.no_oversell";
    await writeFile(input, JSON.stringify([
      { accepted: true, remaining: 1 }, { accepted: true, remaining: 0 }, { accepted: false, remaining: 0 },
    ]));
    await writeFile(driver, `
      import { readFile } from "node:fs/promises";
      let index = 0;
      export default async () => JSON.parse(await readFile(${JSON.stringify(input)}, "utf8"))[index++];
    `);
    await promisify(execFile)(process.execPath, [
      resolve("npm/cli.js"), "capture-node", id, "npm/template/stock.itf.json", driver, file,
    ]);
    const recording = JSON.parse(await readFile(file, "utf8"));
    await rm(input);
    const { checks } = await quintChecks({
      id, recording,
      createDriver() {
        let index = 0;
        return async () => JSON.parse(await readFile(input, "utf8"))[index++];
      },
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    const observations: { checkpoint: string; value: unknown }[] = [];
    await checks.driver(plan, (checkpoint, value) => observations.push({ checkpoint, value }));
    expect(checks.check(plan, observations, checks.model(plan, observations))).toEqual({ kind: "pass" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("quintChecks restores shared stock after the worker is removed", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-shared-"));
  try {
    const file = join(dir, "stock.cjs");
    await writeFile(file, `
      const { workerData: { command, stock } } = require("node:worker_threads");
      const accepted = command === "start" || Atomics.compareExchange(stock, 0, 1, 0) === 1;
      Atomics.store(stock, 1, Number(accepted));
    `);
    const id = "stock.no_oversell";
    const trace = await readFile("npm/template/stock.itf.json", "utf8");
    function createDriver() {
      const stock = new Int32Array(new SharedArrayBuffer(8));
      stock[0] = 1;
      return async (command: Json) => {
        const worker = new threads.Worker(file, { workerData: { command, stock } });
        await once(worker, "exit");
        return { remaining: stock[0], accepted: stock[1] === 1 };
      };
    }
    const { tape } = await recordNodeIO(async () => {
      const drive = createDriver();
      for (const state of JSON.parse(trace).states) await drive(state.command);
    }, { workerMemory: "messages" });
    await rm(file);
    const { checks } = await quintChecks({
      id, createDriver, workerMemory: "messages", recording: { version: 2, law: id, trace, tape },
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    const observations: { checkpoint: string; value: unknown }[] = [];
    await checks.driver(plan, (checkpoint, value) => observations.push({ checkpoint, value }));
    expect(checks.check(plan, observations, checks.model(plan, observations))).toEqual({ kind: "pass" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
