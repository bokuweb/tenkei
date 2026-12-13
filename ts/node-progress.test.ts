import assert from "node:assert/strict";
import { AsyncResource } from "node:async_hooks";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createConnection, createServer } from "node:net";
import type { Socket } from "node:net";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { launchRuntimeDescendant } from "./descendant-capture.ts";
import { trackNodeProgress } from "./node-progress.ts";

const idleOptions = { idleMs: 80, horizonMs: 1_500 };
const testOptions = { timeout: 4_000 };

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((accept) => { resolve = accept; });
  return { promise, resolve };
}

test("reports idle on an unresolved promise while a runner-owned heartbeat is live", testOptions, async () => {
  let beats = 0;
  const heartbeat = setInterval(() => { beats++; }, 5);
  const idle = deferred<number>();
  const deadline = setTimeout(idle.resolve, 2_000, -1);
  try {
    const elapsed = await trackNodeProgress(() => idle.promise, {
      ...idleOptions,
      onIdle: idle.resolve,
    });
    assert.ok(elapsed >= idleOptions.idleMs);
    assert.ok(beats > 0, "the runner heartbeat continued during the observed stall");
    assert.ok(heartbeat.hasRef());
  } finally {
    clearTimeout(deadline);
    clearInterval(heartbeat);
  }
});

test("a pending descendant journal does not make an idle route look active", testOptions, async () => {
  const pending = deferred<number>();
  const deadline = setTimeout(pending.resolve, 2_000, -1);
  try {
    const result = await trackNodeProgress(() => launchRuntimeDescendant(
      { law: "todo.idle", test: "journal idle", route: { kind: "fixed_history", id: "idle" } },
      null,
      () => pending.promise,
      () => assert.fail("the unresolved launch published no comparisons"),
    ), {
      ...idleOptions,
      onIdle: pending.resolve,
    });
    assert.ok(result.value >= idleOptions.idleMs);
    assert.equal(result.telemetry, "missing");
  } finally {
    clearTimeout(deadline);
  }
});

test("an owned unref'ed timer keeps the route active until it fires", testOptions, async () => {
  let idleCount = 0;
  const result = await trackNodeProgress(() => new Promise<string>((resolve) => {
    setTimeout(resolve, 200, "finished").unref();
  }), {
    ...idleOptions,
    onIdle() { idleCount++; },
  });
  assert.equal(result, "finished");
  assert.equal(idleCount, 0);
});

test("an owned unref'ed timer from node:timers/promises keeps the route active", testOptions, async () => {
  let idleCount = 0;
  const result = await trackNodeProgress(() => delay(200, "finished", { ref: false }), {
    ...idleOptions,
    onIdle() { idleCount++; },
  });
  assert.equal(result, "finished");
  assert.equal(idleCount, 0);
});

test("can report idle when the only owned timer is beyond the progress horizon", testOptions, async () => {
  const idle = deferred<number>();
  let farTimer: NodeJS.Timeout | undefined;
  let fired = false;
  try {
    await trackNodeProgress(() => {
      farTimer = setTimeout(() => {
        fired = true;
        idle.resolve(0);
      }, 2_000).unref();
      return idle.promise;
    }, {
      idleMs: idleOptions.idleMs,
      horizonMs: 200,
      onIdle: idle.resolve,
    });
    assert.equal(fired, false);
  } finally {
    clearTimeout(farTimer);
  }
});

test("canceling an owned timer leaves a pending route idle", testOptions, async () => {
  const idle = deferred<boolean>();
  const deadline = setTimeout(idle.resolve, 2_000, false);
  let canceled = false;
  let timer: NodeJS.Timeout | undefined;
  try {
    const idleAfterCancel = await trackNodeProgress(async () => {
      timer = setTimeout(() => idle.resolve(false), 2_000).unref();
      await delay(160);
      clearTimeout(timer);
      canceled = true;
      return idle.promise;
    }, {
      ...idleOptions,
      onIdle() { idle.resolve(canceled); },
    });
    assert.equal(idleAfterCancel, true);
  } finally {
    clearTimeout(deadline);
    clearTimeout(timer);
  }
});

test("refreshing an owned timer extends its pending lifetime", testOptions, async () => {
  let idleCount = 0;
  const result = await trackNodeProgress(() => new Promise<string>((resolve) => {
    const timer = setTimeout(resolve, 280, "finished").unref();
    setTimeout(() => timer.refresh(), 160).unref();
  }), {
    ...idleOptions,
    onIdle() { idleCount++; },
  });
  assert.equal(result, "finished");
  assert.equal(idleCount, 0);
});

test("pending owned loopback I/O keeps the route active during an external server delay", testOptions, async () => {
  const accepted = deferred<Socket>();
  const server = createServer(accepted.resolve);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");

  let idleCount = 0;
  let client: Socket | undefined;
  let peer: Socket | undefined;
  try {
    const finished = trackNodeProgress(async () => {
      client = createConnection({ host: "127.0.0.1", port: address.port });
      client.setEncoding("utf8");
      let data = "";
      client.on("data", (chunk: string) => { data += chunk; });
      await once(client, "end");
      return data;
    }, {
      ...idleOptions,
      onIdle() { idleCount++; },
    });
    peer = await accepted.promise;
    await delay(220);
    peer.end("reply");
    assert.equal(await finished, "reply");
    assert.equal(idleCount, 0);
  } finally {
    client?.destroy();
    peer?.destroy();
    await new Promise<void>((resolve, reject) => {
      server.close((error) => error ? reject(error) : resolve());
    });
  }
});

test("completed file I/O does not mask a later stall", testOptions, async () => {
  const idle = deferred<boolean>();
  const deadline = setTimeout(idle.resolve, 2_000, false);
  let readComplete = false;
  try {
    const idleAfterRead = await trackNodeProgress(async () => {
      const source = await readFile(new URL(import.meta.url), "utf8");
      assert.ok(source.includes("completed file I/O"));
      readComplete = true;
      return idle.promise;
    }, {
      ...idleOptions,
      onIdle() { idle.resolve(readComplete); },
    });
    assert.equal(idleAfterRead, true);
  } finally {
    clearTimeout(deadline);
  }
});

test("time spent in synchronous work does not itself yield an idle verdict", testOptions, async () => {
  let idleCount = 0;
  const value = await trackNodeProgress(() => {
    const end = performance.now() + 160;
    while (performance.now() < end) {
      // Only the host sampler can decide that a pending route has gone idle.
    }
    return 42;
  }, {
    ...idleOptions,
    onIdle() { idleCount++; },
  });
  assert.equal(value, 42);
  assert.equal(idleCount, 0);
});

test("unknown owned activity prevents an idle verdict until it is destroyed", testOptions, async () => {
  const pending = deferred<string>();
  const deadline = setTimeout(pending.resolve, 2_000, "deadline");
  let resource: AsyncResource | undefined;
  let idleCount = 0;
  const finished = trackNodeProgress(() => {
    resource = new AsyncResource("TENKEI_TEST_OWNED_RESOURCE", { requireManualDestroy: true });
    return pending.promise;
  }, {
    ...idleOptions,
    onIdle() {
      idleCount++;
      pending.resolve("idle");
    },
  });
  try {
    await delay(200);
    assert.equal(idleCount, 0);
    resource?.emitDestroy();
    resource = undefined;
    assert.equal(await finished, "idle");
    assert.equal(idleCount, 1);
  } finally {
    clearTimeout(deadline);
    resource?.emitDestroy();
    pending.resolve("finished");
    await finished;
  }
});

test("an awaited direct stdout write stays live while console forwarding is excluded", testOptions, async (context) => {
  const tracker = new URL("./node-progress.ts", import.meta.url).href;
  const script = `
    import { writeSync } from "node:fs";
    import { trackNodeProgress } from ${JSON.stringify(tracker)};

    let finish;
    const pending = new Promise((resolve) => { finish = resolve; });
    const deadline = setTimeout(() => finish("waiting"), 1000);
    const payload = "x".repeat(8 * 1024 * 1024);
    const result = await trackNodeProgress(() => {
      if (process.argv[1] === "console") console.log(payload);
      else process.stdout.write(payload, () => finish("completed"));
      if (process.stdout.writableLength === 0) finish("no backpressure");
      return pending;
    }, { idleMs: 80, horizonMs: 1500, onIdle: () => finish("idle") });
    clearTimeout(deadline);
    writeSync(2, result);
    process.exit(0);
  `;

  async function observe(mode: "console" | "direct"): Promise<string> {
    const child = spawn(process.execPath, ["--input-type=module", "--eval", script, mode], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    // Leave stdout unread so both child writes encounter real OS backpressure.
    let result = "";
    child.stderr.setEncoding("utf8").on("data", (chunk) => { result += chunk; });
    const deadline = setTimeout(() => child.kill("SIGKILL"), 3_000);
    try {
      const [code, signal] = await once(child, "close");
      assert.equal(code, 0, `stdout fixture exited with ${signal ?? code}: ${result}`);
      return result;
    } finally {
      clearTimeout(deadline);
    }
  }

  const [forwarded, awaited] = await Promise.all([observe("console"), observe("direct")]);
  if (forwarded === "no backpressure" || awaited === "no backpressure") {
    context.skip("The unused stdout pipe accepted the entire payload");
    return;
  }
  assert.equal(forwarded, "idle");
  assert.equal(awaited, "waiting");
});
