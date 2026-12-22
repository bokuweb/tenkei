import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { afterAll } from "vitest";
import Old from "queueold";
import Fixed from "queuefixed";

const { ENGINE, VERSION, SCENARIO: scenario, VIEW, RECORD } = process.env;
const api = await import(ENGINE === "tenkei" ? process.env.LOCAL_API : "@tanstack/oracles");
const app = VERSION === "application";
const invalidation = ["overweight", "normal"].includes(scenario);
const labels = ["load", "reuse", "finish"];
const events = [];
const seen = [];
const rows = [];
const changes = [];
const release = Promise.withResolvers();
const store = new Map();
let completion;
let queue;
let child;
let lines;
let closed;

afterAll(() => {
  if (child?.exitCode === null) child.kill();
  writeFileSync(RECORD, JSON.stringify({ events, seen, rows }));
});

function record(owner, key, value) {
  events.push(value === null ? { invalidate: { owner, key } } : { write: { owner, key } });
  if (key === "1") changes.push({ owner, value });
}

async function cacheStep(id) {
  if (id === 0) {
    const bin = app ? "key-cache" : "cache-invalidation";
    const dir = app ? bin : bin + "/" + VERSION;
    const file = process.platform === "win32" ? bin + ".exe" : bin;
    const path = new URL("../../../target/" + dir + "/debug/" + file, import.meta.url);
    child = spawn(fileURLToPath(path), [scenario, "--split"], { stdio: ["pipe", "pipe", "inherit"] });
    closed = once(child, "close");
    lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  } else {
    child.stdin.write("next\n");
  }
  const row = JSON.parse((await lines.next()).value);
  if (id === 1 && app) record(1, "1", row.value);
  if (id === 2) {
    assert.equal((await lines.next()).done, true);
    assert.deepEqual(await closed, [0, null]);
    record(2, "1", row.value);
    if (row.lateKey !== null) record(0, row.lateKey, row.final);
  }
  return row;
}

function commit(owner, key, value) {
  store.set(key, value);
  record(owner, key, value);
}

async function queueStep(id) {
  if (id === 0) {
    queue = new (VERSION === "before" ? Old : Fixed)({ concurrency: 1 });
    const controller = new AbortController();
    const reason = new Error("cancelled");
    const cancel = () => {
      controller.abort(reason);
      events.push({ cancel: 0 });
    };
    const pending = queue.add(() => {
      if (scenario !== "outside") cancel();
      return release.promise;
    }, { signal: controller.signal });
    if (scenario === "outside") cancel();
    completion = pending.then(() => {
      if (scenario === "guarded" && store.has("1")) return;
      commit(0, "1", scenario === "same-value" ? 2 : 0);
    }, error => assert.equal(error, reason));
    return { value: null };
  }
  if (id === 1) {
    commit(1, "1", 1);
    return { value: store.get("1") };
  }
  if (scenario !== "recovered") commit(2, "1", 2);
  release.resolve();
  await completion;
  await queue.onIdle();
  if (scenario === "recovered") commit(2, "1", 2);
  return { value: 2, final: store.get("1") };
}

const latest = scenario === "overweight" ? null : 2;
const owed = invalidation ? [{ owner: 2, value: latest }] : [{ owner: 1, value: 1 }, { owner: 2, value: 2 }];
api.oracleProperty({
  id: "key-reuse",
  law: {
    statement: "An older completion cannot replace a later generation of the same key",
    authority: "quick_cache invalidation and p-queue abort contracts",
    limits: "Three sequential histories and a single delayed load",
  },
  histories: labels,
  label: name => name,
  async driver(name, emit) {
    const id = labels.indexOf(name);
    events.push({ start: id });
    const row = await (app || invalidation ? cacheStep(id) : queueStep(id));
    rows.push(row);
    if (id === 2) emit(VIEW, VIEW === "final" ? row.final : changes.slice());
    events.push({ end: id });
  },
  model: name => name === "finish" ? [{ checkpoint: VIEW, value: VIEW === "final" ? latest : owed }] : [],
  check(name, trace, expected) {
    seen.push({ name, trace: structuredClone(trace) });
    return api.differs("key-reuse", "ownership", trace, expected) ?? api.pass;
  },
});
