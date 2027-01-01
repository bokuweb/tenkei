import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  arbitrary, atOracleCheckpoint, createOracleFailureFidelity, differs, oracleProperty, pass, violation,
} from "../../npm/laws.ts";

const file = fileURLToPath(import.meta.url);
const scenario = process.env.TENKEI_LAW_FIXTURE;

function run(fixture: string, extra: Record<string, string> = {}) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-replay-test-"));
  const events = join(dir, "events.jsonl");
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT;
  for (const key of Object.keys(env)) if (key.startsWith("ORACLE_")) delete env[key];
  try {
    const result = spawnSync(process.execPath, ["--test", file], {
      encoding: "utf8",
      env: { ...env, TENKEI_LAW_FIXTURE: fixture, TENKEI_ORACLE_EVENTS: events, ORACLE_SEED: "42", ...extra },
    });
    if (result.error) throw result.error;
    const records = readFileSync(events, "utf8").trim().split("\n").map(line => JSON.parse(line));
    assert.equal(records[0].file, file);
    return { output: result.stdout + result.stderr, status: result.status, event: records.at(-1) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

if (scenario === "probe" || scenario === "missing-probe") {
  oracleProperty({
    id: "stock.capacity",
    law: { statement: "Stock reaches zero", authority: "stock", limits: "one unit" },
    histories: {
      arbitrary: arbitrary.boolean(),
      states: [{ name: "empty", probe: "stock#reserve" }],
      fixed: [{ name: "sold", history: true }, { name: "available", history: false }],
      runs: 4,
    },
    predict: reserved => ({ empty: reserved }),
    probeHistories: { empty: { entered: { fixed: "sold" }, notEntered: { fixed: "available" } } },
    model: reserved => reserved ? 0 : 1,
    driver: (reserved, observe) => {
      if (scenario === "probe") globalThis.__oracleProbe?.("stock#reserve", reserved);
      const result = { remaining: reserved ? 0 : 1 };
      observe("view", result);
      result.remaining = 2;
    },
    check: (_, trace, remaining) => differs("view", "stock.capacity", trace[0].value, { remaining }) ?? pass,
  });
} else if (scenario === "notify" || scenario === "notify-error") {
  let completion: Promise<void>;
  oracleProperty<number, number>({
    id: "order.delivery",
    law: { statement: "Deliver the submitted order", authority: "queue", limits: "two orders" },
    histories: [1, 2],
    driver(id, publish) {
      completion = new Promise<void>((resolve, reject) => setImmediate(() => {
        if (scenario === "notify-error") reject(new Error("delivery rejected"));
        else {
          publish("delivered", id);
          resolve();
        }
      }));
    },
    observeUntil: () => completion,
    model: id => id,
    check: (_, trace, id) => differs("delivered", "order.delivery", trace.map(o => o.value), [id]) ?? pass,
  });
} else if (scenario === "repeat") {
  let calls = 0;
  oracleProperty<number, number>({
    id: "repeat.quantity",
    law: { statement: "Repeat quantities consistently", authority: "stock", limits: "three inputs" },
    histories: [1, 2, 3],
    repeatFirst: 2,
    driver: (n, observe) => observe("quantity", n),
    model: n => n === Number(process.env.DRIFT_AT) ? ++calls : n,
    check: () => pass,
  });
} else if (scenario) {
  const id = "limits.quantity";
  const indexed = arbitrary.constant(0);
  indexed.sample = (_, i = 0) => i;
  oracleProperty<number, number>({
    id,
    law: { statement: "Reject invalid quantities", authority: "quantity policy", limits: "up to 100" },
    histories: scenario === "finite" || scenario === "calibration" ? [1, 3] : {
      arbitrary: scenario === "scaled" ? indexed : arbitrary.integer({ min: 0, max: 100 }),
      fixed: scenario === "fixed" ? [{ name: "out of bounds", history: 7 }] : [],
      constructed: scenario === "constructed" ? [{ name: "double", enters: [], build: n => n + 200 }] : [],
      runs: scenario === "scaled" ? 1 : 20,
    },
    model: n => {
      if (scenario === "model") throw new Error("unavailable specification");
      return n;
    },
    driver: (n, observe) => observe("quantity", n),
    check: (_, trace, n) => {
      if (scenario === "scaled") return n === 1 ? violation("quantity", "invalid", id) : pass;
      if (scenario === "repaired" || scenario === "calibration") return differs("quantity", id, trace[0].value, n) ?? pass;
      if (scenario === "constructed") return n >= 200 ? violation("overflow", "duplicate", id) : pass;
      if (n === 0) return violation("zero", "missing", id);
      return n >= 2 ? violation("quantity", "invalid", id) : pass;
    },
    calibrations: scenario === "calibration" ? [{
      name: "missed fault", law: id, history: { enumerated: 1 }, corrupt: trace => trace,
    }] : [],
  });
} else {
  test("observeUntil waits for each delivery and propagates rejected completion", () => {
    const ok = run("notify");
    assert.equal(ok.status, 0, ok.output);
    const failed = run("notify-error");
    assert.equal(failed.status, 1, failed.output);
    assert.match(failed.output, /delivery rejected/);
  });
  const shared = { pending: true };
  const other = { pending: true };
  const cycle: { item?: unknown } = {};
  cycle.item = cycle;
  const plans = {
    records: [{ pending: true, n: 1 }, { pending: true, n: 2 }],
    aliased: [shared, shared],
    interleaved: [shared, other, shared, { pending: true }, other, shared],
    deep: [{ item: shared, backup: other }, { item: null }],
    sharedChild: [{ item: shared }, { item: shared }],
    childRow: [{ item: shared }, shared],
    cycle: [cycle],
    deeper: [{ item: { state: shared } }],
    mixed: [{ pending: true }, 2],
    dated: [new Date(0)],
    dense: [1, null, undefined, -0, NaN, true, "a", 2n],
    nested: [[1]],
    sparse: Object.assign(new Array(1), { note: "keep" }),
    extra: Object.assign([1], { note: "keep" }),
    resolved: [1],
  };
  for (const [name, original] of Object.entries(plans)) {
    const expected = structuredClone(original);
    function consume(plan: unknown[]) {
      assert.deepEqual(plan, expected);
      if (Array.isArray(plan[0])) plan[0].pop();
      if (name === "interleaved") {
        const rows = plan as typeof shared[];
        assert.equal(rows[5], rows[0]);
        assert.equal(rows[2], rows[0]);
        assert.equal(rows[4], rows[1]);
        rows[5].pending = false;
        assert.deepEqual(rows.map(row => row.pending), [false, true, false, true, true, false]);
        rows[4].pending = false;
        assert.deepEqual(rows.map(row => row.pending), [false, false, false, true, false, false]);
      }
      if (name === "deep") {
        const [row] = plan as { item: typeof shared; backup: typeof shared }[];
        row.item.pending = false;
        assert.equal(row.backup.pending, true);
        row.backup.pending = false;
      }
      if (name === "sharedChild" || name === "childRow") {
        const first = plan[0] as { item: typeof shared };
        assert.equal(first.item, name === "childRow" ? plan[1] : (plan[1] as typeof first).item);
        first.item.pending = false;
      }
      if (name === "cycle") assert.equal((plan[0] as typeof cycle).item, plan[0]);
      if (name === "deeper") (plan[0] as { item: { state: typeof shared } }).item.state.pending = false;
      if (name === "records" || name === "aliased" || name === "mixed") {
        (plan[0] as typeof shared).pending = false;
        if (name === "aliased") assert.equal(plan[1], plan[0]);
      }
      plan.pop();
    }
    oracleProperty<unknown[], void>({
      id: "plan." + name,
      law: { statement: "Each reader receives the original plan", authority: "history isolation", limits: name },
      histories: [original],
      resolve: name === "resolved" ? history => Object.defineProperty(history, "slice", {
        value: () => { throw new Error("Resolved plans can override slice"); },
      }) : undefined,
      driver: consume,
      model: consume,
      check: plan => {
        consume(plan);
        return pass;
      },
      reached: plan => {
        assert.deepEqual(plan, expected);
        assert.deepEqual(original, expected);
        return [];
      },
    });
  }

  oracleProperty<boolean, number>({
    id: "stock.snapshot",
    law: { statement: "Each reader sees the published stock", authority: "stock", limits: "one publication" },
    histories: [false, true],
    driver: (boxed, observe) => {
      const stock = { count: 1 };
      observe("stock", boxed ? stock : stock.count);
      stock.count = 2;
    },
    model: (boxed, trace) => {
      assert.deepEqual(trace[0].value, boxed ? { count: 1 } : 1);
      trace[0].checkpoint = "model";
      if (boxed) (trace[0].value as { count: number }).count = 3;
      return 1;
    },
    check: (boxed, trace, count) => {
      assert.deepEqual(trace, [{ checkpoint: "stock", value: boxed ? { count } : count }]);
      trace[0].value = 4;
      return pass;
    },
    reached: (boxed, trace) => {
      assert.deepEqual(trace, [{ checkpoint: "stock", value: boxed ? { count: 1 } : 1 }]);
      return [];
    },
  });

  test("repeatFirst detects model drift only within the requested prefix", () => {
    const second = run("repeat", { DRIFT_AT: "2", TENKEI_STRICT: "0" });
    assert.equal(second.status, 1, second.output);
    assert.match(second.output, /nondeterministic in expected/);
    const third = run("repeat", { DRIFT_AT: "3", TENKEI_STRICT: "0" });
    assert.equal(third.status, 0, third.output);
    const strict = run("repeat", { DRIFT_AT: "3", TENKEI_STRICT: "1" });
    assert.equal(strict.status, 1, strict.output);
    assert.match(strict.output, /nondeterministic in expected/);
    const replay = run("repeat", { DRIFT_AT: "2", ORACLE_PROPERTY: "repeat.quantity", ORACLE_PATH: "1" });
    assert.equal(replay.status, 0, replay.output);
    assert.equal(replay.event.replayRuns, 1);
  });

  test("repeatFirst requires a positive safe integer at registration", () => {
    for (const repeatFirst of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      assert.throws(() => oracleProperty({
        id: "invalid.repeat." + repeatFirst,
        law: { statement: "Repeat consistently", authority: "stock", limits: "one input" },
        histories: [1], repeatFirst, driver: () => {}, model: () => 1, check: () => pass,
      }, () => {}), /repeatFirst/);
    }
  });

  /** A replay names its history, so its failure is not random. */
  function assertReplayed(replay: Record<string, unknown>, { random: _, ...original }: Record<string, unknown>) {
    assert.deepEqual(replay, original);
  }

  test("replay includes the budget that made a later history reachable", () => {
    const first = run("scaled", { ORACLE_RUNS_MULTIPLIER: "2" });
    assert.equal(first.event.path, "1", first.output);
    assert.match(first.output, /Replay: .*ORACLE_RUNS_MULTIPLIER=2/);
    const replay = run("scaled", {
      ORACLE_PROPERTY: first.event.id, ORACLE_UNIT: first.event.unit, ORACLE_PATH: first.event.path,
      ORACLE_RUNS_MULTIPLIER: "2",
    });
    assertReplayed(replay.event, first.event);
    assert.match(run("calibration", { ORACLE_RUNS_MULTIPLIER: "2" }).output, /Replay: .*ORACLE_RUNS_MULTIPLIER=2/);
  });

  test("a generated violation shrinks to the same checkpoint and replays one case after repair", () => {
    const first = run("generated");
    assert.equal(first.status, 1, first.output);
    assert.equal(first.event.kind, "failed");
    assert.equal(first.event.checkpoint, "quantity");
    assert.match(first.event.path, /^0:/);
    assert.match(first.output, /Reduced: 2\b/);
    assert.match(first.output, /Different failure: .*zero/);
    const replay = { ORACLE_PROPERTY: first.event.id, ORACLE_UNIT: first.event.unit, ORACLE_PATH: first.event.path };
    const failed = run("generated", replay);
    assert.equal(failed.status, 1);
    assert.equal(first.event.random, true);
    assertReplayed(failed.event, first.event);
    assert.match(failed.output, /Original: 2\b/);
    const fixed = run("repaired", replay);
    assert.equal(fixed.status, 0, fixed.output);
    assert.equal(fixed.event.kind, "replay");
    assert.equal(fixed.event.path, first.event.path);
    const wrong = run("repaired", { ...replay, ORACLE_PATH: "0:9999" });
    assert.equal(wrong.status, 1);
    assert.match(wrong.output, /absent shrink candidate/);
    assert.equal(wrong.event.kind, "registered");
  });

  test("a checked replay distinguishes input drift from a repaired property", () => {
    const dir = mkdtempSync(join(tmpdir(), "tenkei-expected-"));
    try {
      const first = run("generated", { TENKEI_SAVE_FAILURES: dir });
      const [name] = readdirSync(dir);
      const selection = {
        ORACLE_PROPERTY: first.event.id, ORACLE_UNIT: first.event.unit, ORACLE_PATH: first.event.path,
        TENKEI_EXPECT_CASE: join(dir, name),
      };
      const repaired = run("repaired", selection);
      assert.equal(repaired.status, 0, repaired.output);
      assert.equal(repaired.event.caseChecked, true);
      const drift = run("repaired", { ...selection, ORACLE_PATH: "0" });
      assert.equal(drift.status, 1);
      assert.match(drift.output, /Replay input mismatch/);
      assert.equal(drift.event.kind, "registered");
      const broad = run("repaired", { TENKEI_EXPECT_CASE: selection.TENKEI_EXPECT_CASE });
      assert.equal(broad.status, 1);
      assert.match(broad.output, /requires a seed and path replay/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  for (const kind of ["finite", "fixed", "constructed"]) {
    test(kind + " failure replays the original law, checkpoint and input", () => {
      const original = run(kind);
      assert.equal(original.status, 1, original.output);
      assert.equal(original.event.kind, "failed");
      const replay = run(kind, {
        ORACLE_PROPERTY: original.event.id, ORACLE_PATH: original.event.path,
        ...(original.event.unit ? { ORACLE_UNIT: original.event.unit } : {}),
      });
      assert.equal(replay.status, 1);
      assertReplayed(replay.event, original.event);
      assert.equal(replay.output.match(/Original: (\d+)/)?.[1], original.output.match(/Reduced: (\d+)/)?.[1]);
    });
  }

  test("a missing probe fails a correct observation and later writes leave checkpoints intact", () => {
    const clean = run("probe");
    assert.equal(clean.status, 0, clean.output);
    const absent = run("missing-probe");
    assert.equal(absent.status, 1);
    assert.equal(absent.event.checkpoint, "states");
    assert.match(absent.event.difference, /missing/);
  });

  test("a broken model never supplies mutation evidence", () => {
    const invalid = run("model");
    assert.equal(invalid.status, 1);
    assert.match(invalid.output, /unavailable specification/);
    assert.equal(invalid.event.kind, "registered");
  });

  test("a surviving calibration stays a harness failure on replay", () => {
    const result = run("calibration", {
      ORACLE_PROPERTY: "limits.quantity", ORACLE_PATH: "1", ORACLE_CALIBRATION: "missed fault",
    });
    assert.equal(result.status, 1);
    assert.match(result.output, /failed calibration missed fault/);
    assert.equal(result.event.kind, "registered");
  });

  test("a different failing checkpoint cannot replace the original failure", async () => {
    const fidelity = createOracleFailureFidelity<number>();
    const fail = (checkpoint: string) => atOracleCheckpoint("stock", checkpoint, () => { throw new Error("failed"); });
    await assert.rejects(fidelity.run(10, () => fail("reserve")));
    await fidelity.run(0, () => fail("empty"));
    await assert.rejects(fidelity.assert(() => fidelity.run(1, () => fail("reserve"))), /Different failure .*empty/);
  });
}
