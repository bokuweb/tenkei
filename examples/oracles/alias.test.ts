import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { hasSharedReferenceOrAccessor } from "../../npm/law-evidence.ts";
import { oracleProperty, violation } from "../../npm/laws.ts";

const fixture = process.env.TENKEI_ALIAS_FIXTURE;
const id = "requests.identity";
if (fixture) {
  const first = { quantity: 1 };
  const second = fixture === "shared" ? first : { ...first };
  const other = fixture === "getter" ? { get item() { return first; } } : { item: second };
  oracleProperty({
    id,
    law: { statement: "Reject duplicate requests", authority: "requests", limits: "two requests" },
    histories: [[{ item: first }, other]],
    driver: () => { console.log("ran driver"); },
    model: () => false,
    check: () => violation("accepted", "duplicate request", id),
  });
} else {
  test("the identity check handles cycles without evaluating getters", () => {
    const cycle: unknown[] = [];
    cycle.push(cycle);
    const record = { get value() { throw new Error("unexpected getter"); } };
    assert.equal(hasSharedReferenceOrAccessor(cycle), true);
    assert.equal(hasSharedReferenceOrAccessor([record]), true);
    assert.equal(hasSharedReferenceOrAccessor([{}, {}]), false);
  });

  test("JSON cases preserve independent objects and refuse changed reference identity", () => {
    const dir = mkdtempSync(join(tmpdir(), "tenkei-alias-"));
    const events = join(dir, "events.jsonl");
    const run = (mode: string, extra: Record<string, string> = {}) => {
      const env = { ...process.env };
      delete env.NODE_TEST_CONTEXT;
      for (const key of Object.keys(env)) if (key.startsWith("ORACLE_")) delete env[key];
      const result = spawnSync(process.execPath, ["--test", fileURLToPath(import.meta.url)], {
        encoding: "utf8",
        env: { ...env, TENKEI_ALIAS_FIXTURE: mode, TENKEI_ORACLE_EVENTS: events, ORACLE_SEED: "42", ...extra },
      });
      const output = result.stdout + result.stderr;
      assert.equal(result.status, 1, output);
      return output;
    };
    try {
      const save = { TENKEI_SAVE_FAILURES: dir };
      const shared = run("shared", save);
      assert.match(shared, /OracleViolation/);
      assert.match(shared, /shared references/);
      assert.match(shared, /Replay: .*ORACLE_PATH=0/);
      const getter = run("getter", save);
      assert.match(getter, /OracleViolation/);
      assert.match(getter, /accessors/);
      assert.match(getter, /Replay: .*ORACLE_PATH=0/);
      assert.deepEqual(readdirSync(dir), ["events.jsonl"]);
      const event = JSON.parse(readFileSync(events, "utf8").trim().split("\n").at(-1)!);
      assert.equal(event.kind, "failed");
      assert.match(run("distinct", save), /Saved /);
      const file = readdirSync(dir).find(name => name.endsWith(".json"))!;
      const replay = { ORACLE_PROPERTY: id, ORACLE_PATH: event.path, TENKEI_EXPECT_CASE: join(dir, file) };
      assert.match(run("distinct", replay), /ran driver/);
      const changed = run("getter", replay);
      assert.match(changed, /Replay input mismatch/);
      assert.doesNotMatch(changed, /ran driver/);
      const drift = run("shared", replay);
      assert.match(drift, /Replay input mismatch/);
      assert.doesNotMatch(drift, /ran driver/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
