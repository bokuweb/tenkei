import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir, uptime } from "node:os";
import { join } from "node:path";
import { monitorEventLoopDelay, performance } from "node:perf_hooks";
import test from "node:test";
import { setInterval as nodeInterval } from "node:timers";
import { scheduler, setImmediate as nextTurn, setInterval as interval, setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { promisify } from "node:util";
import { install } from "@sinonjs/fake-timers";

import { trackNodeProgress } from "./node-progress.ts";

const runFixture = promisify(execFile);
const spawnFixture = spawn;
const tracker = new URL("./node-clock.ts", import.meta.url).href;
const { withNodeClockTracking } = await import("./node-clock.ts");

async function runNodeFixture(source: string): Promise<void> {
  await runFixture(process.execPath, ["--input-type=module", "--eval", source], { timeout: 2_000 });
}

const realClockPaths = {
  "Date.now": () => Date.now(),
  "new Date": () => new Date(),
  "Date()": () => Reflect.apply(Date, undefined, [0]),
  "performance.now": () => performance.now(),
  "performance.eventLoopUtilization": () => performance.eventLoopUtilization(),
  "perf_hooks.monitorEventLoopDelay": () => monitorEventLoopDelay(),
  "process.hrtime": () => process.hrtime(),
  "process.hrtime.bigint": () => process.hrtime.bigint(),
  "process.uptime": () => process.uptime(),
  "os.uptime": () => uptime(),
  "AbortSignal.timeout": () => AbortSignal.timeout(10),
  "global real timer that was unref'ed and cleared": () => clearTimeout(setTimeout(() => {}, 10).unref()),
  "node:timers interval": () => clearInterval(nodeInterval(() => {}, 10)),
  "node:timers/promises delay": () => delay(1, 42),
  "node:timers/promises interval": async () => {
    for await (const value of interval(1, 42)) {
      assert.equal(value, 42);
      break;
    }
  },
  "node:timers/promises scheduler": () => scheduler.wait(1),
  "promisified timeout": () => promisify(setTimeout)(1, 42),
  "timed Atomics.wait": () => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 0),
  "timed Atomics.waitAsync": () => {
    const atomics = Atomics as typeof Atomics & {
      waitAsync(array: Int32Array, index: number, value: number, timeout: number): { value: string };
    };
    assert.equal(atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 0).value, "timed-out");
  },
};

for (const [name, exercise] of Object.entries(realClockPaths)) {
  test(name + " records clock use", async () => {
    const state = { clocked: false };
    await withNodeClockTracking(state, exercise);
    assert.equal(state.clocked, true);
  });
}

test("sync routes retain their return and throw behavior", () => {
  const value = { clocked: false };
  assert.equal(withNodeClockTracking(value, () => {
    Date.now();
    assert.equal(value.clocked, true);
    return 42;
  }), 42);
  assert.equal(value.clocked, true);

  const error = new Error("app error");
  assert.throws(() => withNodeClockTracking({ clocked: false }, () => { throw error; }), (caught) => caught === error);
});

test("deterministic dates, fake clocks, and turn scheduling stay unclocked", async () => {
  const state = { clocked: false };
  await withNodeClockTracking(state, async () => {
    class UserDate extends Date {}
    const fixed = new UserDate(1);
    assert.equal(Object.getPrototypeOf(fixed), UserDate.prototype);
    assert.equal(new Date(2).constructor, Date);
    assert.equal(fixed.getTime(), 1);
    assert.equal(Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 1), "not-equal");
    await nextTurn();
    await new Promise<void>((resolve) => process.nextTick(resolve));
    await new Promise<void>((resolve) => queueMicrotask(resolve));
    const clock = install({ now: 100, toFake: ["Date", "performance", "setTimeout", "clearTimeout"] });
    try {
      let fired = false;
      setTimeout(() => { fired = true; }, 2);
      clock.tick(2);
      assert.equal(fired, true);
      assert.equal(new Date().getTime(), 102);
      assert.equal(globalThis.performance.now(), 2);
      assert.equal(Date.now(), 102);
    } finally {
      clock.uninstall();
    }
  });
  assert.equal(state.clocked, false);
});

test("a native child launch clocks its own route and later routes", async () => {
  await runNodeFixture(`
    import assert from "node:assert/strict";
    import { execFile } from "node:child_process";
    import { promisify } from "node:util";
    import { withNodeClockTracking } from ${JSON.stringify(tracker)};

    let finishSibling;
    const waiting = new Promise((resolve) => { finishSibling = resolve; });
    const sibling = { clocked: false };
    const siblingRun = withNodeClockTracking(sibling, () => waiting);
    const owner = { clocked: false };
    const execute = promisify(execFile);
    assert.equal(promisify(execute), execute);
    try {
      await withNodeClockTracking(owner, async () => {
        const done = execute(process.execPath, ["-p", "42"]);
        assert.ok(done.child.pid);
        assert.equal(owner.clocked, true);
        assert.equal((await done).stdout.trim(), "42");
      });
    } finally {
      finishSibling();
      await siblingRun;
    }
    assert.equal(sibling.clocked, false);
    const subsequent = { clocked: false };
    withNodeClockTracking(subsequent, () => {});
    assert.equal(subsequent.clocked, true);
  `);
});

test("a native launch during module load can make later routes clock-dependent", async () => {
  await runNodeFixture(`
    import assert from "node:assert/strict";
    import { execFileSync } from "node:child_process";
    import { withNodeClockTracking } from ${JSON.stringify(tracker)};

    Date.now();
    const initial = { clocked: false };
    withNodeClockTracking(initial, () => {});
    assert.equal(initial.clocked, false);

    const output = execFileSync(process.execPath, ["-p", "42"], { encoding: "utf8" }).trim();
    const route = { clocked: false };
    assert.equal(withNodeClockTracking(route, () => output), "42");
    assert.equal(route.clocked, true);
  `);
});

test("launches by the test runner do not taint a later application route", async () => {
  const temp = await mkdtemp(join(tmpdir(), "tenkei-node-clock-"));
  try {
    const directory = join(temp, "node_modules", "vitest");
    const runner = join(directory, "runner.mjs");
    await mkdir(directory, { recursive: true });
    await writeFile(runner, `
      import { execFileSync } from "node:child_process";
      export function launch(depth) {
        if (depth > 0) return launch(depth - 1);
        return execFileSync(process.execPath, ["-p", "42"], { encoding: "utf8" }).trim();
      }
      export function start() {
        return new Promise((resolve) => setImmediate(() => {
          resolve(execFileSync(process.execPath, ["-p", "42"], { encoding: "utf8" }).trim());
        }));
      }
    `);
    await runNodeFixture(`
      import assert from "node:assert/strict";
      import { launch, start } from ${JSON.stringify(pathToFileURL(runner).href)};
      import { withNodeClockTracking } from ${JSON.stringify(tracker)};
      assert.equal(await start(), "42");
      const route = { clocked: false };
      withNodeClockTracking(route, () => {});
      assert.equal(route.clocked, false);

      Error.stackTraceLimit = 1;
      const application = { clocked: false };
      assert.equal(withNodeClockTracking(application, () => launch(12)), "42");
      assert.equal(application.clocked, true);
      assert.equal(Error.stackTraceLimit, 1);
    `);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
});

test("constructing a Worker counts as a native launch before it can respond", async () => {
  await runNodeFixture(`
    import assert from "node:assert/strict";
    import { once } from "node:events";
    import { createRequire } from "node:module";
    import { Worker } from "node:worker_threads";
    import { withNodeClockTracking } from ${JSON.stringify(tracker)};

    const require = createRequire(import.meta.url);
    assert.equal(require("node:worker_threads").Worker, Worker);
    assert.equal(Worker.prototype.constructor, Worker);
    class RouteWorker extends Worker {}
    const workerRoute = { clocked: false };
    const worker = withNodeClockTracking(workerRoute, () => new RouteWorker(
      'require("node:worker_threads").parentPort.postMessage(42)', { eval: true, execArgv: [] },
    ));
    const exit = once(worker, "exit");
    assert.equal(workerRoute.clocked, true);
    assert.ok(worker instanceof RouteWorker);
    assert.ok(worker instanceof Worker);
    assert.equal(worker.constructor, RouteWorker);
    assert.deepEqual(await once(worker, "message"), [42]);
    assert.deepEqual(await exit, [0]);

    const laterRoute = { clocked: false };
    withNodeClockTracking(laterRoute, () => {});
    assert.equal(laterRoute.clocked, true);
  `);
});

test("a native launch that throws still leaves the route clock-dependent", async () => {
  await runNodeFixture(`
    import assert from "node:assert/strict";
    import { Worker } from "node:worker_threads";
    import { withNodeClockTracking } from ${JSON.stringify(tracker)};

    const route = { clocked: false };
    withNodeClockTracking(route, () => {
      assert.throws(() => new Worker("invalid.js"), { code: "ERR_WORKER_PATH" });
      assert.equal(route.clocked, true);
    });
  `);
});

test("a fast owned file read marks the route before its await resumes", async () => {
  const state = { clocked: false };
  const clocked = await withNodeClockTracking(state, async () => {
    const source = await readFile(new URL(import.meta.url), "utf8");
    assert.ok(source.includes("a fast owned file read"));
    return state.clocked;
  });
  assert.equal(clocked, true);
  assert.equal(state.clocked, true);
});

test("an external pending read and a sibling's clock use stay outside the route", async () => {
  const externalRead = readFile(new URL(import.meta.url));
  const clean = { clocked: false };
  const clocked = { clocked: false };
  const cleanRoute = withNodeClockTracking(clean, async () => {
    const buffer = await externalRead;
    assert.ok(buffer.length > 0);
  });
  const clockedRoute = withNodeClockTracking(clocked, async () => {
    await nextTurn();
    Date.now();
    assert.equal(clocked.clocked, true);
  });
  await Promise.all([cleanRoute, clockedRoute]);
  assert.equal(clean.clocked, false);
  assert.equal(clocked.clocked, true);
});

test("a route that has returned stays unclocked when its background callback reads the clock", async () => {
  const state = { clocked: false };
  let background!: Promise<void>;
  withNodeClockTracking(state, () => {
    background = nextTurn().then(() => { Date.now(); });
  });
  await background;
  assert.equal(state.clocked, false);
});

test("the progress watcher's own clock probes stay outside the route", { timeout: 2_000 }, async () => {
  const state = { clocked: false };
  let finish!: () => void;
  const waiting = new Promise<void>((resolve) => { finish = resolve; });
  await trackNodeProgress(
    () => withNodeClockTracking(state, async () => { await waiting; }),
    { idleMs: 20, horizonMs: 100, onIdle: finish },
  );
  assert.equal(state.clocked, false);
});

test("a fake clock installed before import keeps its behavior and can restore tracked native clocks", async () => {
  const script = `
    import assert from "node:assert/strict";
    import { install } from "@sinonjs/fake-timers";
    const clock = install({ now: 100, toFake: ["Date", "performance", "hrtime", "setTimeout", "clearTimeout"] });
    const fakeTimeout = setTimeout;
    const { withNodeClockTracking } = await import(${JSON.stringify(tracker)});
    const fake = { clocked: false };
    try {
      withNodeClockTracking(fake, () => {
        assert.equal(setTimeout, fakeTimeout);
        let fired = false;
        setTimeout(() => { fired = true; }, 2);
        clock.tick(2);
        assert.equal(fired, true);
        assert.equal(Date.now(), 102);
        assert.equal(performance.now(), 2);
        assert.deepEqual(process.hrtime(), [0, 2_000_000]);
      });
      assert.equal(fake.clocked, false);
    } finally {
      clock.uninstall();
    }
    for (const read of [() => Date.now(), () => new Date(), () => process.hrtime.bigint()]) {
      const real = { clocked: false };
      withNodeClockTracking(real, read);
      assert.equal(real.clocked, true);
    }
  `;
  await runNodeFixture(script);
});

test("Node stdout forwarding stays unclocked while a direct stdout completion is clocked", { timeout: 4_000 }, async (context) => {
  const script = `
    import { once } from "node:events";
    import { writeSync } from "node:fs";
    import { withNodeClockTracking } from ${JSON.stringify(tracker)};

    const state = { clocked: false };
    await withNodeClockTracking(state, async () => {
      const payload = "x".repeat(8 * 1024 * 1024);
      if (process.argv[1] === "console") console.log(payload);
      else process.stdout.write(payload);
      if (process.stdout.writableLength === 0) {
        writeSync(2, "free\\n");
        return;
      }
      writeSync(2, "blocked\\n");
      await once(process.stdout, "drain");
    });
    writeSync(2, String(state.clocked));
  `;
  async function observe(mode: "console" | "direct"): Promise<string> {
    const child = spawnFixture(process.execPath, ["--input-type=module", "--eval", script, mode], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let result = "";
    child.stderr.setEncoding("utf8").on("data", (chunk) => {
      result += chunk;
      if (result.includes("\n")) child.stdout.resume();
    });
    const deadline = setTimeout(() => child.kill("SIGKILL"), 3_000);
    try {
      const [code] = await once(child, "close");
      assert.equal(code, 0, result);
      return result;
    } finally {
      clearTimeout(deadline);
    }
  }
  const [forwarded, direct] = await Promise.all([observe("console"), observe("direct")]);
  if (forwarded.startsWith("free\n") || direct.startsWith("free\n")) {
    context.skip("The unused stdout pipe accepted the entire payload");
    return;
  }
  assert.equal(forwarded, "blocked\nfalse");
  assert.equal(direct, "blocked\ntrue");
});
