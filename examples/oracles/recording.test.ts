import { execFile } from "node:child_process";
import fs from "node:fs";
import { mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { expect, test } from "vitest";
import { once } from "node:events";
import threads from "node:worker_threads";
import { quintChecks, recordNodeIO, type Recording } from "tenkei/oracles";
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

test("a mismatch preserves the whole live history for CLI and Oracles replay", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-failure-"));
  try {
    const id = "stock.no_oversell";
    const directory = join(dir, "failures");
    const input = join(dir, "remaining");
    const driver = join(dir, "driver.mjs");
    const source = { spec: "npm/template/stock.qnt", test: "reserveTest", seed: "42" };
    await writeFile(input, "1");
    const createDriver = () => {
      let index = 0;
      const state = { remaining: 0, accepted: true };
      return async () => {
        state.remaining = Number(await readFile(input, "utf8"));
        state.accepted = index++ < 2;
        return state;
      };
    };
    const { checks } = await quintChecks({ id, source, capture: { mode: "node", directory }, createDriver });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    const observations: { checkpoint: string; value: unknown }[] = [];
    await checks.driver(plan, (checkpoint, value) => observations.push({ checkpoint, value: structuredClone(value) }));
    const verdict = checks.check(plan, observations, checks.model(plan, observations));
    expect(verdict).toMatchObject({ kind: "violation", checkpoint: "1", difference: "/remaining" });
    const files = await readdir(directory);
    expect(files).toHaveLength(1);
    const path = join(directory, files[0]);
    expect((await stat(path)).mode & 0o077).toBe(0);
    const recording: Recording = JSON.parse(await readFile(path, "utf8"));
    expect(recording).toMatchObject({
      version: 2, law: id, failure: { historyIndex: 0, seed: "42", mismatch: { step: 1, path: "/remaining" } },
    });
    expect(recording.tape.calls).toHaveLength(3);
    await rm(input);
    const { checks: offline } = await quintChecks({ id, recording, createDriver });
    const replayed: typeof observations = [];
    await offline.driver(plan, (checkpoint, value) => replayed.push({ checkpoint, value: structuredClone(value) }));
    expect(offline.check(plan, replayed, offline.model(plan, replayed))).toEqual(verdict);

    const program = `
      import { readFile } from "node:fs/promises";
      export function createDriver() {
        let index = 0;
        return async () => {
          const n = Number(await readFile(${JSON.stringify(input)}, "utf8"));
          return { remaining: n, accepted: index++ < 2 };
        };
      }
    `;
    const run = () => promisify(execFile)(process.execPath, [resolve("npm/cli.js"), "offline", path, driver]);
    await writeFile(driver, program);
    await expect(run()).rejects.toMatchObject({
      code: 1, stderr: JSON.stringify(recording.failure?.mismatch) + "\n",
    });
    await writeFile(driver, program.replace("remaining: n", "remaining: index === 0 ? n : 0"));
    await expect(run()).resolves.toMatchObject({ stdout: "verified 2 steps (stock.no_oversell)\n" });
    await writeFile(driver, program.replace("const n = Number", "const n = index === 2 ? 0 : Number"));
    await expect(run()).rejects.toMatchObject({ code: 2 });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);

test("web capture saves the factory effects and ignores passing runs", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-web-"));
  try {
    const id = "stock.no_oversell";
    let stock = 1;
    let reads = 0;
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { directory: dir, mode: "web" },
      async createDriver(io) {
        let n = await io.call("stock", "initial", () => { reads++; return stock; });
        return command => {
          const accepted = command === "start" || n > 0;
          if (accepted && command !== "start") n--;
          return { accepted, remaining: n };
        };
      },
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    await checks.driver(plan, () => {});
    expect(await readdir(dir)).toEqual([]);
    stock = 2;
    await checks.driver(plan, () => {});
    await checks.driver(plan, () => {});
    expect(reads).toBe(3);
    const files = await readdir(dir);
    expect(files).toHaveLength(2);
    const recording = JSON.parse(await readFile(join(dir, files[0]), "utf8"));
    expect(recording).toMatchObject({ version: 1, failure: { mismatch: { step: 0 } } });
    expect(recording.tape.calls).toHaveLength(1);
    recording.failure.mismatch.law = "another";
    await expect(quintChecks({ id, recording, createDriver: () => () => null })).rejects.toThrow("failure metadata");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);

test("capture selects the exact generated Quint history when several share the same seed", async () => {
  const directory = await mkdtemp(join(tmpdir(), "tenkei-multiple-"));
  try {
    const id = "todo.unique_ids";
    const { checks } = await quintChecks({
      id, source: { spec: "specs/todo.qnt", invariant: "uniqueIds", seed: "1", samples: 24, maxSteps: 12, count: 4 },
      capture: { mode: "web", directory },
      createDriver: () => () => null,
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const first = JSON.stringify(checks.histories[0].steps);
    const plan = checks.histories.find(({ steps }) => JSON.stringify(steps) !== first);
    if (!plan) throw Error("Expected distinct Quint histories");
    await checks.driver(plan, () => {});
    const [file] = await readdir(directory);
    const recording = JSON.parse(await readFile(join(directory, file), "utf8"));
    expect(recording.failure.historyIndex).toBe(plan.index);
    const { checks: offline } = await quintChecks({ id, recording, createDriver: () => () => null });
    expect(offline.histories).toEqual([plan]);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 30000);

test("a thrown reservation preserves its reads and replays the full model after repair", async () => {
  const directory = await mkdtemp(join(tmpdir(), "tenkei-throw-"));
  try {
    const id = "stock.no_oversell";
    const input = join(directory, "stock");
    const failure = new RangeError("duplicate reservation");
    await writeFile(input, "1");
    const createDriver = () => {
      let index = 0;
      return async () => {
        const n = Number(await readFile(input, "utf8"));
        if (index++ === 1) throw failure;
        return { accepted: true, remaining: n };
      };
    };
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { mode: "node", directory }, createDriver,
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    await expect(checks.driver(plan, () => {})).rejects.toBe(failure);
    await rm(input);
    const files = await readdir(directory);
    expect(files).toHaveLength(1);
    const path = join(directory, files[0]);
    const recording = JSON.parse(await readFile(path, "utf8"));
    expect(recording.failure).toEqual({
      seed: "1", historyIndex: 0, exception: { step: 1, name: "RangeError", message: "duplicate reservation" },
    });
    expect(recording.tape.calls).toHaveLength(2);
    const { checks: offline } = await quintChecks({ id, recording, createDriver });
    await expect(offline.driver(plan, () => {})).rejects.toBe(failure);
    const driver = join(directory, "driver.mjs");
    const program = `
      import { readFile } from "node:fs/promises";
      let index = 0;
      export default async () => {
        const i = index++;
        if (i === 2) return { accepted: false, remaining: 0 };
        const n = Number(await readFile(${JSON.stringify(input)}, "utf8"));
        if (i === 1) throw new RangeError("duplicate reservation");
        return { accepted: true, remaining: n - i };
      };
    `;
    const run = () => promisify(execFile)(process.execPath, [resolve("npm/cli.js"), "offline", path, driver]);
    await writeFile(driver, program);
    await expect(run()).rejects.toMatchObject({ code: 2, stderr: "duplicate reservation\n" });
    const fixed = program.replace('if (i === 1) throw new RangeError("duplicate reservation");', "");
    await writeFile(driver, fixed);
    await expect(run()).resolves.toMatchObject({ stdout: "verified 2 steps (stock.no_oversell)\n" });
    await writeFile(driver, fixed.replace("accepted: false", "accepted: true"));
    await expect(run()).rejects.toMatchObject({ code: 1, stderr: expect.stringContaining('"step":2') });
    await writeFile(driver, fixed.replace("i === 2", "i === 3"));
    await expect(run()).rejects.toMatchObject({ code: 2 });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 30000);

test("factory errors keep setup effects, while observer errors produce no recording", async () => {
  const directory = await mkdtemp(join(tmpdir(), "tenkei-setup-"));
  try {
    const id = "stock.no_oversell";
    const failure = Object.create(null);
    let reads = 0;
    let broken = false;
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { mode: "web", directory },
      async createDriver(io) {
        await io.call("load", null, () => ++reads);
        if (broken) throw failure;
        return () => null;
      },
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    await expect(checks.driver(plan, () => { throw Error("observer"); })).rejects.toThrow("observer");
    expect(await readdir(directory)).toEqual([]);
    broken = true;
    await expect(checks.driver(plan, () => {})).rejects.toBe(failure);
    const [file] = await readdir(directory);
    const recording = JSON.parse(await readFile(join(directory, file), "utf8"));
    expect(recording.failure.exception).toEqual({ step: "setup", name: "object", message: "Unprintable thrown value" });
    const createDriver = async (io: import("tenkei/io").IOContext) => {
      const n = await io.call("load", null, () => ++reads);
      expect(n).toBe(2);
      throw failure;
    };
    const { checks: offline } = await quintChecks({ id, recording, createDriver });
    await expect(offline.driver(plan, () => {})).rejects.toBe(failure);
    expect(reads).toBe(2);
    await rm(directory, { recursive: true });
    await writeFile(directory, "occupied");
    await expect(checks.driver(plan, () => {})).rejects.toMatchObject({
      errors: [failure, expect.objectContaining({ code: "EEXIST" })],
    });
    recording.failure.exception.step = -1;
    await expect(quintChecks({ id, recording, createDriver })).rejects.toThrow("failure metadata");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 30000);

test.each(["capture", "capture-node"])("%s keeps a thrown command and reuses the default driver", async mode => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-cli-throw-"));
  try {
    const cli = resolve("npm/cli.js");
    const driver = join(dir, "driver.mjs");
    const path = join(dir, "tape.json");
    const file = join(dir, "stock");
    const id = "stock.no_oversell";
    const command = (...args: string[]) => promisify(execFile)(process.execPath, [cli, ...args]);
    await writeFile(file, "1");
    const read = mode === "capture" ? 'io.call("stock", null, load)' : "load()";
    const program = `
      import { readFile } from "node:fs/promises";
      const load = () => readFile(${JSON.stringify(file)}, "utf8");
      export function createDriver() { throw Error("unexpected factory"); }
      let index = 0;
      export default async (command, io) => {
        if (index++ === 0) return { accepted: true, remaining: 1 };
        if (index === 3) return { accepted: false, remaining: 0 };
        const count = Number(await ${read});
        if (count === 1) throw Error("reservation failed");
        return { accepted: true, remaining: count - 1 };
      }
    `;
    await writeFile(driver, program);
    const failure = { code: 2, stderr: "reservation failed\n" };
    await expect(command(mode, id, "npm/template/stock.itf.json", driver, path)).rejects.toMatchObject(failure);
    await rm(file);
    const recording = JSON.parse(await readFile(path, "utf8"));
    expect(recording.failure).toEqual({
      source: "itf", exception: { step: 1, name: "Error", message: "reservation failed" },
    });
    expect(recording.tape.calls).toHaveLength(1);
    await expect(command("offline", path, driver)).rejects.toMatchObject(failure);
    await writeFile(driver, program.replace("count === 1", "count < 1"));
    await expect(command("offline", path, driver)).resolves.toMatchObject({ stdout: "verified 2 steps (stock.no_oversell)\n" });
    const { checks } = await quintChecks({
      id, recording,
      createDriver(io) {
        const load = () => readFile(file, "utf8");
        return async command => {
          if (command === "start") return { accepted: true, remaining: 1 };
          const count = await (mode === "capture" ? io.call("stock", null, load) : load());
          if (count === "1") throw Error("reservation failed");
          return null;
        };
      },
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    expect(checks.histories).toMatchObject([{ index: 0 }]);
    await expect(checks.driver(checks.histories[0], () => {})).rejects.toThrow("reservation failed");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("a rejected batch preserves a late effect and still rejects a changed call on replay", async () => {
  const directory = await mkdtemp(join(tmpdir(), "tenkei-late-"));
  try {
    const id = "stock.no_oversell";
    let live = 0;
    const events: string[] = [];
    const failure = Error("reservation rejected");
    const factory = (key: string) => (io: import("tenkei/io").IOContext) => async () => {
      void io.call("notify", key, async () => {
        live++;
        await new Promise(resolve => setTimeout(resolve, 25));
        return "sent";
      }).then(value => events.push(value), () => {});
      throw failure;
    };
    const createDriver = factory("first");
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { mode: "web", directory }, createDriver,
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    await expect(checks.driver(plan, () => {})).rejects.toBe(failure);
    expect(events).toEqual(["sent"]);
    const [file] = await readdir(directory);
    const recording = JSON.parse(await readFile(join(directory, file), "utf8"));
    expect(recording.tape.calls).toHaveLength(1);
    const replay = async (driver: typeof createDriver) => {
      const { checks: offline } = await quintChecks({ id, recording, createDriver: driver });
      await offline.driver(plan, () => {});
    };
    await expect(replay(createDriver)).rejects.toBe(failure);
    expect(events).toEqual(["sent", "sent"]);
    await expect(replay(factory("other"))).rejects.toMatchObject({ kind: "drift" });
    await expect(replay(() => async () => { throw failure; })).rejects.toMatchObject({ kind: "unused" });
    expect(live).toBe(1);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}, 30000);

test("capture-node keeps a late write on a thrown command and replays it without touching disk", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-late-node-"));
  try {
    const cli = resolve("npm/cli.js");
    const driver = join(dir, "driver.mjs");
    const path = join(dir, "tape.json");
    const input = join(dir, "stock");
    const output = join(dir, "audit");
    await writeFile(input, "1");
    const program = `
      import { readFile, writeFile } from "node:fs/promises";
      export default () => {
        void readFile(${JSON.stringify(input)}, "utf8")
          .then(value => writeFile(${JSON.stringify(output)}, value))
          .catch(() => {});
        throw Error("batch aborted");
      }
    `;
    await writeFile(driver, program);
    const run = (...args: string[]) => promisify(execFile)(process.execPath, [cli, ...args]);
    const failure = { code: 2, stderr: "batch aborted\n" };
    await expect(run("capture-node", "stock.no_oversell", "npm/template/stock.itf.json", driver, path))
      .rejects.toMatchObject(failure);
    expect(await readFile(output, "utf8")).toBe("1");
    expect(JSON.parse(await readFile(path, "utf8")).tape.calls).toHaveLength(2);
    await rm(input);
    await rm(output);
    await expect(run("offline", path, driver)).rejects.toMatchObject(failure);
    await expect(stat(output)).rejects.toMatchObject({ code: "ENOENT" });
    await writeFile(driver, program.replace(JSON.stringify(output), JSON.stringify(output + ".changed")));
    await expect(run("offline", path, driver)).rejects.toMatchObject({
      code: 2, stderr: expect.stringContaining("I/O input changed at index 1"),
    });
    await expect(stat(output + ".changed")).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);

test("a capture deadline leaves no partial file and never runs an invalid configuration", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-deadline-"));
  try {
    const driver = join(dir, "driver.mjs");
    const path = join(dir, "tape.json");
    await writeFile(driver, `
      export default (command, io) => {
        void io.call("batch", command, () => new Promise(() => {}));
        throw Error("aborted");
      }
    `);
    const run = (ms: string) => promisify(execFile)(process.execPath, [
      resolve("npm/cli.js"), "capture", "--settle-timeout-ms", ms,
      "stock.no_oversell", "npm/template/stock.itf.json", driver, path,
    ]);
    await expect(run("0")).rejects.toMatchObject({ code: 2, stderr: expect.stringContaining("Usage:") });
    await expect(run("30")).rejects.toMatchObject({ code: 2, stderr: expect.stringContaining("Timed out") });
    await expect(stat(path)).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("a failed reservation records a delayed audit and detects input drift without writing offline", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-timer-"));
  try {
    const id = "stock.no_oversell";
    const output = join(dir, "audit");
    const failure = Error("reservation rejected");
    const createDriver = () => () => {
      setTimeout(() => void writeFile(output, "rejected").catch(() => {}), 25);
      throw failure;
    };
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { mode: "node", directory: dir }, createDriver,
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    await expect(checks.driver(plan, () => {})).rejects.toBe(failure);
    expect(await readFile(output, "utf8")).toBe("rejected");
    await rm(output);
    const [file] = await readdir(dir);
    const path = join(dir, file);
    const recording = JSON.parse(await readFile(path, "utf8"));
    expect(recording.tape.calls).toHaveLength(1);
    expect(recording.failure.exception).toMatchObject({ step: 0, message: failure.message });
    const { checks: offline } = await quintChecks({ id, recording, createDriver });
    await expect(offline.driver(plan, () => {})).rejects.toBe(failure);
    const driver = join(dir, "driver.mjs");
    const program = `
      import { writeFile } from "node:fs/promises";
      export default () => {
        setTimeout(() => void writeFile(${JSON.stringify(output)}, "rejected").catch(() => {}), 25);
        throw Error("reservation rejected");
      }
    `;
    const run = () => promisify(execFile)(process.execPath, [resolve("npm/cli.js"), "offline", path, driver]);
    await writeFile(driver, program);
    await expect(run()).rejects.toMatchObject({ code: 2, stderr: "reservation rejected\n" });
    await writeFile(driver, program.replace('"rejected"', '"changed"'));
    await expect(run()).rejects.toMatchObject({
      code: 2, stderr: expect.stringContaining("I/O input changed at index 0"),
    });
    await expect(stat(output)).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);

test.each(["abort", "timer", "read", "worker"])("a rejected %s callback preserves a complete Quint history and replays its audit offline", async kind => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-callback-"));
  try {
    const id = "stock.no_oversell";
    const directory = join(dir, "failures");
    const audit = join(dir, "audit");
    const failure = new RangeError("audit rejected");
    const commandError = new Error("command rejected");
    let payload = "rollback";
    let broken = true;
    let failCommand = false;
    const createDriver = () => {
      let remaining = 1;
      return (command: Json) => {
        if (command === "start") {
          const write = async () => {
            await writeFile(audit, payload);
            if (broken) throw failure;
          };
          if (kind === "read") fs.readFile(audit + ".input", error => {
            expect(error?.code).toBe("ENOENT");
            return write();
          });
          else if (kind === "worker") new threads.Worker("0", { eval: true }).once("exit", write);
          else if (kind === "timer") setImmediate(write);
          else {
            const controller = new AbortController();
            controller.signal.onabort = write;
            controller.abort();
          }
          if (failCommand) throw commandError;
        }
        const accepted = remaining > 0;
        if (command !== "start" && accepted) remaining--;
        return { remaining, accepted };
      };
    };
    const { checks } = await quintChecks({
      id, source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
      capture: { mode: "node", directory }, createDriver,
    });
    if (!Array.isArray(checks.histories)) throw Error("Expected enumerated histories");
    const [plan] = checks.histories;
    const capture = () => checks.driver(plan, () => {});
    await expect(capture()).rejects.toBe(failure);
    expect(await readFile(audit, "utf8")).toBe(payload);
    await rm(audit);
    const [file] = await readdir(directory);
    const recording = JSON.parse(await readFile(join(directory, file), "utf8"));
    expect(recording.failure).toEqual({
      historyIndex: 0, seed: "1", exception: { step: "callback", name: "RangeError", message: failure.message },
    });
    if (kind === "worker") expect(recording.tape.calls.length).toBeGreaterThan(2);
    else expect(recording.tape.calls).toHaveLength(kind === "read" ? 2 : 1);
    const { checks: offline } = await quintChecks({ id, recording, createDriver });
    const replay = () => offline.driver(plan, () => {});
    await expect(replay()).rejects.toBe(failure);
    payload = "changed";
    await expect(replay()).rejects.toMatchObject({ kind: "drift" });
    payload = "rollback";
    broken = false;
    await replay();
    await expect(stat(audit)).rejects.toMatchObject({ code: "ENOENT" });
    broken = true;
    failCommand = true;
    await expect(capture()).rejects.toBe(commandError);
    const next = (await readdir(directory)).find(name => name !== file)!;
    const second = JSON.parse(await readFile(join(directory, next), "utf8"));
    expect(second.failure.exception).toMatchObject({ step: 0, message: commandError.message });
    const { checks: prior } = await quintChecks({ id, recording: second, createDriver });
    await expect(prior.driver(plan, () => {})).rejects.toBe(commandError);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);

test("capture-node saves callback errors and still rejects incomplete or changed I/O", async () => {
  const dir = await mkdtemp(join(tmpdir(), "tenkei-itf-callback-"));
  try {
    const driver = join(dir, "driver.mjs");
    const file = join(dir, "recording.json");
    const output = join(dir, "audit");
    const program = `
      import { writeFile } from "node:fs/promises";
      ${await readFile("npm/template/driver.js", "utf8")}
      const controller = new AbortController();
      controller.signal.addEventListener("abort", async () => {
        await writeFile(${JSON.stringify(output)}, "rollback");
        throw Error("audit rejected");
      });
      controller.abort();
    `;
    const run = (...args: string[]) => promisify(execFile)(process.execPath, [resolve("npm/cli.js"), ...args]);
    const capture = () => run("capture-node", "--settle-timeout-ms", "500", "stock.no_oversell",
      "npm/template/stock.itf.json", driver, file);
    const offline = () => run("offline", file, driver);
    const error = { code: 2, stderr: "audit rejected\n" };
    await writeFile(driver, program);
    await expect(capture()).rejects.toMatchObject(error);
    const saved = JSON.parse(await readFile(file, "utf8"));
    expect(saved.failure).toEqual({
      source: "itf", exception: { step: "callback", name: "Error", message: "audit rejected" },
    });
    expect(await readFile(output, "utf8")).toBe("rollback");
    await rm(output);
    await expect(offline()).rejects.toMatchObject(error);
    await writeFile(driver, program.replace('"rollback"', '"changed"'));
    await expect(offline()).rejects.toMatchObject({ code: 2, stderr: expect.stringContaining("I/O input changed") });
    await writeFile(driver, program.replace('throw Error("audit rejected");', ''));
    expect((await offline()).stdout).toContain("verified 2 steps");
    await expect(stat(output)).rejects.toMatchObject({ code: "ENOENT" });
    await rm(file);
    await writeFile(driver, program + '\nsetInterval(() => {}, 1000);');
    await expect(capture()).rejects.toMatchObject({ code: 2, stderr: expect.stringContaining("Timed out") });
    await expect(stat(file)).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}, 30000);
