import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { writeFileSync } from "node:fs";
import { setImmediate as turn } from "node:timers/promises";
import { afterAll } from "vitest";
import Old from "queueold";
import Fixed from "queuefixed";

const { ENGINE, VERSION, SCENARIO, VIEW, RECORD } = process.env;
const api = await import(ENGINE === "tenkei" ? process.env.LOCAL_API : "@tanstack/oracles");
const tokio = VIEW === "permit";
const queue = tokio ? undefined : new (VERSION === "before" ? Old : Fixed)({ concurrency: 1 });
const release = Promise.withResolvers();
const reason = new Error("cancelled");
const events = [];
const seen = [];
const writes = [];
const receivers = [];
function publish(source, target, checkpoint, value) {
  events.push({ notify: { source, target } });
  receivers[target](checkpoint, value);
}

let completion;
let child;
let lines;
let closed;
afterAll(() => {
  if (child?.exitCode === null) child.kill();
  writeFileSync(RECORD, JSON.stringify({ events, seen, writes }));
});

async function notify(name, emit) {
  if (name === "owner") {
    events.push({ start: 0 });
    const exe = process.platform === "win32" ? "tokio-notify.exe" : "tokio-notify";
    const path = new URL("../../../target/tokio-notify/" + VERSION + "/debug/" + exe, import.meta.url);
    child = spawn(fileURLToPath(path), [SCENARIO, "--split"], { stdio: ["pipe", "pipe", "inherit"] });
    closed = once(child, "close");
    lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    assert.equal((await lines.next()).value, "ready");
    if (SCENARIO === "drop") events.push({ cancel: 0 });
    events.push({ end: 0 });
    return;
  }
  events.push({ start: 1 });
  child.stdin.end("next\n");
  const result = JSON.parse((await lines.next()).value);
  assert.equal((await lines.next()).done, true);
  assert.deepEqual(await closed, [0, null]);
  assert.equal(result.value, result.ok);
  emit("permit", result.value);
  events.push({ end: 1 });
}

api.oracleProperty({
  id: "isolation",
  law: {
    statement: tokio ? "The next waiter retains the single permit" : "A cancelled job cannot commit into the next history",
    authority: tokio ? "Tokio Notify #7996" : "p-queue AbortSignal and the success continuation",
    limits: "Two consecutive histories sharing one resource",
  },
  histories: ["owner", "successor"],
  label: name => name,
  async driver(name, emit) {
    if (tokio) return notify(name, emit);
    receivers.push(emit);
    if (name === "owner") {
      events.push({ start: 0 });
      const controller = new AbortController();
      const cancel = () => {
        controller.abort(reason);
        events.push({ cancel: 0 });
      };
      const pending = queue.add(() => {
        if (SCENARIO === "inside") cancel();
        return release.promise;
      }, { signal: controller.signal });
      if (SCENARIO !== "inside") cancel();
      completion = pending.then(() => {
        writes.push(0);
        events.push({ effect: 0 });
        return "committed";
      }, error => {
        assert.equal(error, reason);
        return "cancelled";
      }).then(async outcome => {
        await release.promise;
        publish(0, SCENARIO === "redirect" ? 1 : 0, "outcome", outcome);
      });
      events.push({ end: 0 });
      return;
    }
    events.push({ start: 1 });
    release.resolve();
    await completion;
    const result = await queue.add(() => {
      writes.push(1);
      events.push({ effect: 1 });
      return 1;
    });
    await queue.onIdle();
    await turn();
    publish(1, 1, "writes", VIEW === "ledger" ? writes.slice() : [result]);
    events.push({ end: 1 });
  },
  model(name) {
    if (name === "owner") return [];
    return tokio ? [{ checkpoint: "permit", value: true }] : [{ checkpoint: "writes", value: [1] }];
  },
  check(name, trace, expected) {
    seen.push({ name, trace: structuredClone(trace) });
    return api.differs("isolation", "ownership", trace, expected) ?? api.pass;
  },
});
