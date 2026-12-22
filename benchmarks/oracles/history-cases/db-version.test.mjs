import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { accessSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { afterAll } from "vitest";

const { ENGINE, VERSION, SCENARIO: scenario, VIEW, RECORD } = process.env;
const api = await import(ENGINE === "tenkei" ? process.env.LOCAL_API : "@tanstack/oracles");
const sqlite = VERSION === "application";
const labels = ["snapshot", "delete", "recreate", "release"];
const events = [];
const seen = [];
const rows = [];
let child;
let lines;
let closed;

afterAll(() => {
  if (child?.exitCode === null) child.kill();
  writeFileSync(RECORD, JSON.stringify({ events, seen, rows }));
});

async function advance(id) {
  if (id === 0) {
    const bin = sqlite ? "version-db" : "fjall-version";
    const dir = sqlite ? bin : bin + "/" + VERSION;
    const file = process.platform === "win32" ? bin + ".exe" : bin;
    const path = new URL("../../../target/" + dir + "/debug/" + file, import.meta.url);
    accessSync(path);
    child = spawn(fileURLToPath(path), [scenario, "--split"], { stdio: ["pipe", "pipe", "inherit"] });
    closed = once(child, "close");
    lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  } else child.stdin.write("next\n");
  const line = await lines.next();
  assert.ok(!line.done, "Database fixture stopped before " + labels[id]);
  const row = JSON.parse(line.value);
  if (id === 3) {
    assert.equal((await lines.next()).done, true);
    assert.deepEqual(await closed, [0, null]);
  }
  return row;
}

// Fjall exposes conflicts, not per-key epochs. Label the known mutations in
// this fixed schedule and use the attempt that actually published the result.
function fjallCommits(id, row) {
  const missing = scenario === "missing";
  const first = missing ? null : [1, 1];
  const current = missing ? [1, 1] : [2, 1];
  if (id === 3) {
    const snapshot = row.attempts.length === 1 ? first : current;
    return [{ owner: 0, key: "result", base: null, version: [1, 1], deleted: false, reads: [["item", snapshot]] }];
  }
  if (missing && id < 2) return [];
  const versions = [first, missing ? null : [1, 2], current];
  return [{ owner: id, key: "item", base: versions[id - 1] ?? null, version: versions[id], deleted: id === 1 }];
}

const expectedValue = sqlite ? (scenario === "retry" ? 21 : 20) : (scenario === "equal" ? 3 : 5);
const expectedAttempts = sqlite && scenario !== "retry" ? [0] : [0, 1];
const observation = (value, attempts) => VIEW === "final" ? value : { value, attempts };

api.oracleProperty({
  id: "db-version",
  law: {
    statement: "A write derived from an obsolete snapshot must conflict before publication",
    authority: "Fjall optimistic transactions and SQLite application version checks",
    limits: "Four ordered histories with at most one retry",
  },
  histories: labels,
  label: name => name,
  async driver(name, emit) {
    const id = labels.indexOf(name);
    events.push({ start: id });
    const row = await advance(id);
    rows.push(row);
    for (const commit of sqlite ? row.commits : fjallCommits(id, row)) events.push({ commit });
    if (id === 3) emit(VIEW, observation(sqlite ? row.value : row.result, row.attempts));
    events.push({ end: id });
  },
  model: name => name === "release" ? [{ checkpoint: VIEW, value: observation(expectedValue, expectedAttempts) }] : [],
  check(name, trace, expected) {
    seen.push({ name, trace: structuredClone(trace) });
    return api.differs("db-version", "ownership", trace, expected) ?? api.pass;
  },
});
