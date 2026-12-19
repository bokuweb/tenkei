import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, beforeAll, test } from "vitest";
import { subjects } from "./subjects.mjs";

const local = process.env.ENGINE !== "tanstack";
const api = process.env.ENGINE === "baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const { date } = process.env.FIXED_ONLY === "1" ? subjects.fixed : subjects.old;
const id = process.env.REQUEST_ID;
const unit = id === "partial" ? "minutes" : "months";
const shape = process.env.REQUEST_SHAPE;
const mode = process.env.REQUEST_COPY;
const runs = Number(process.env.REQUEST_RUNS ?? 1);
const size = Number(process.env.REQUEST_COUNT);
const intermittent = process.env.REQUEST_INTERMITTENT === "1";
const swap = process.env.REQUEST_SWAP;
const replace = Number(process.env.REQUEST_REPLACE ?? 0);
const nested = shape.startsWith("nested");
const byChild = shape.startsWith("nested-child-");
const multi = shape.startsWith("nested-child-multi-");
const shared = shape.endsWith("shared");
const byIdentity = shared || shape.endsWith("distinct");
const input = Array.from({ length: size }, (_, i) => {
  const amount = byIdentity ? 1 : i % 3;
  if (shape === "numbers") return amount;
  const duration = { amount, unit };
  if (multi) return { original: { ...duration }, duration };
  return nested ? { duration } : duration;
});
if (shared) {
  for (let i = 2; i < size; i += 3) {
    if (byChild) input[i].duration = input[i - 2].duration;
    else input[i] = input[i - 2];
  }
}
const record = { calls: 0, checks: 0, converted: 0, modeled: 0 };
const last = read(input.at(-1));
const constant = fc.constant(input);
const source = process.env.REQUEST_FRESH === "1"
  ? constant.map(rows => {
      record.generated = (record.generated ?? 0) + 1;
      return rows.map(row => nested ? { duration: { ...row.duration } } : { ...row });
    })
  : constant;
if (process.env.REQUEST_PROFILE) {
  const { profile } = await import("./cpu.mjs");
  let stop;
  beforeAll(async () => { stop = await profile(process.env.REQUEST_PROFILE, size, record); });
  afterAll(() => stop());
}
let begin;
let cpu;
beforeAll(() => {
  if (process.env.REQUEST_THREAD_TIME === "1") cpu = process.threadCpuUsage();
  begin = performance.now();
});
afterAll(() => {
  record.suiteMs = performance.now() - begin;
  if (cpu) {
    const { user, system } = process.threadCpuUsage(cpu);
    record.threadMs = (user + system) / 1000;
  }
  writeFileSync(process.env.REQUEST_LOG, JSON.stringify(record, (_, v) => Number.isNaN(v) ? "NaN" : v));
});

function read(row) {
  if (shape === "numbers") return { amount: row, unit };
  return nested ? row.duration : row;
}

function requests(rows) {
  if (!byIdentity) return rows;
  if (byChild && new Set(rows).size !== rows.length) throw new Error("Distinct parents collapsed");
  if (multi && new Set(rows.map(row => row.original)).size !== rows.length) throw new Error("Originals collapsed");
  return new Set(byChild ? rows.map(read) : rows);
}

api.oracleProperty({
  id,
  law: { statement: byIdentity ? "Count each request object once" : "Elapsed time equals the sum of all requests", authority: "Day.js", limits: String(size) },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(p => fc.sample(source, p)) : source,
    runs, fixedSeeds: [],
  },
  driver: (rows, publish) => {
    record.calls++;
    if (size === 3) record.input = structuredClone(rows);
    if (byIdentity) record.received = (record.received ?? 0) + requests(rows).size;
    const pending = mode === "split" ? rows.map(row => nested ? structuredClone(row) : { ...row })
      : mode === "merge" ? Array.from(new Map(rows.map(row => [JSON.stringify(row), row])).values())
      : mode === "deep" ? structuredClone(rows) : mode === "slice" ? rows.slice() : rows;
    let total = 0;
    for (const row of requests(pending)) {
      const duration = byChild ? row : read(row);
      const ms = duration.unit === "months" ? date.duration({ months: duration.amount }).asMilliseconds()
        : date(0).add(date.duration({ hours: 0, minutes: duration.amount })).valueOf();
      if (mode !== "readonly" && mode !== "merge" && mode !== "external") {
        duration.amount = ms;
        duration.unit = "ms";
      }
      total += ms;
      record.converted++;
    }
    publish("elapsed", total);
    if (mode === "external") return Promise.resolve().then(() => {
      read(input[0]).amount = 1;
      record.sourceAmount = read(input[0]).amount;
    });
  },
  model: rows => {
    if (size === 3) record.modelInput = structuredClone(rows);
    let expected = 0;
    for (const row of requests(rows)) {
      const { unit, amount } = byChild ? row : read(row);
      expected += amount * (unit === "ms" ? 1 : unit === "months" ? 365 * 7200000 : 60000);
      record.modeled++;
    }
    return expected;
  },
  check: (rows, trace, expected) => {
    if (byIdentity) record.checked = (record.checked ?? 0) + requests(rows).size;
    if (intermittent) {
      const a = size - 4;
      const b = size - 1;
      const linked = read(rows[a]) === read(rows[b]);
      if (linked !== (record.checks % 3 === 2)) throw new Error("Unexpected sharing in snapshot");
      if (linked) record.sharedChecks = (record.sharedChecks ?? 0) + 1;
      const next = record.checks % 3 === 1 ? read(input[a]) : last;
      if (nested) input[b].duration = next;
      else input[b] = next;
    }
    if (swap === "1" || swap === "drift") {
      const a = size - (swap === "drift" ? 2 : 4);
      const b = size - 1;
      if (read(input[record.checks % 2 ? a : b]) !== last) throw new Error("Stale request order");
      if (nested) [input[a].duration, input[b].duration] = [input[b].duration, input[a].duration];
      else [input[a], input[b]] = [input[b], input[a]];
      record.swaps = (record.swaps ?? 0) + 1;
    }
    for (let i = size - replace; i < size; i++) {
      if (nested) input[i].duration = { ...input[i].duration };
      else input[i] = { ...input[i] };
      record.replacements = (record.replacements ?? 0) + 1;
    }
    record.checks++;
    record.actual = trace[0].value;
    record.expected = expected;
    return api.differs("elapsed", id, record.actual, expected) ?? api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
