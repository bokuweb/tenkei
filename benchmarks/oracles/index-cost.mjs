import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { Session } from "node:inspector/promises";

const size = 16383;
const runs = 12;
const engines = ["uncached", "baseline", "tenkei"];

async function sample(engine, mode, profile) {
  assert.ok(engines.includes(engine));
  const folder = engine === "tenkei" ? "" : engine + "/";
  const { oracleProperty, pass } = await import("../../npm/dist/" + folder + "npm/laws.js");
  const edits = mode.startsWith("tail-") ? Number(mode.slice(5)) : 0;
  const make = () => Array.from({ length: size }, (_, n) => ({ item: { n } }));
  const swap = mode === "swap" || mode === "rows";
  const input = make();
  if (mode === "shared") input.at(-1).item = input[0].item;
  if (swap || mode === "alias") input.at(-2).item.n = size - 1;
  const last = input.at(-1).item;
  const histories = Array.from({ length: runs - 1 }, () => mode === "fresh" ? make() : input);
  let execute;
  let checks = 0;
  oracleProperty({
    id: "snapshot.cost",
    law: { statement: "Only shared children see writes", authority: "input", limits: mode },
    histories,
    driver(rows) {
      rows[0].item.n = -1;
      assert.equal(rows.at(-1).item.n, mode === "shared" ? -1 : size - 1);
    },
    model: rows => rows[0].item.n,
    check(rows, _, expected) {
      assert.equal(expected, 0);
      assert.equal(rows.at(-1).item.n, mode === "shared" ? 0 : size - 1);
      const a = size - 2;
      const b = size - 1;
      if (swap) assert.equal(input[checks % 2 ? a : b].item, last);
      if (mode === "swap") [input[a].item, input[b].item] = [input[b].item, input[a].item];
      if (mode === "rows") [input[a], input[b]] = [input[b], input[a]];
      if (mode === "alias") {
        assert.equal(rows[a].item === rows[b].item, checks % 3 === 2);
        input[a].item = checks % 3 === 1 ? input[b].item : { n: b };
      }
      if (mode === "first") input[0].item = { n: 0 };
      if (mode === "middle") {
        const i = Math.floor(size / 2);
        input[i].item = { n: i };
      }
      for (let i = size - edits; i < size; i++) input[i].item = { n: i };
      if (mode === "four") for (const row of input.slice(-4)) row.item = { ...row.item };
      if (mode === "pair") input.at(-2).item = { n: size - 2 };
      if (mode === "replace" || mode === "pair") input.at(-1).item = { n: size - 1 };
      checks++;
      return pass;
    },
  }, (_, body) => { execute = body; });
  const session = new Session();
  if (profile) {
    session.connect();
    await session.post("HeapProfiler.startSampling", {
      samplingInterval: 16384, includeObjectsCollectedByMajorGC: true, includeObjectsCollectedByMinorGC: true,
    });
  }
  const start = process.threadCpuUsage();
  await execute();
  const cpu = process.threadCpuUsage(start);
  assert.equal(checks, runs);
  if (!profile) return (cpu.user + cpu.system) / 1000;
  const { profile: { head } } = await session.post("HeapProfiler.stopSampling");
  session.disconnect();
  function bytes(node, initial = false) {
    const frame = node.callFrame;
    const inside = initial || (frame.functionName === "historyCopier" && frame.url.endsWith("/laws.js"));
    return (inside ? node.selfSize : 0) + node.children.reduce((n, child) => n + bytes(child, inside), 0);
  }
  const allocated = bytes(head);
  assert.ok(allocated > 0);
  return allocated;
}

const args = process.argv.slice(2);
const [arg, mode, profile] = args.filter(value => value !== "--order" && value !== "--positions" && value !== "--sparse");
if (mode) {
  console.log(await sample(arg, mode, profile));
} else {
  const results = [];
  const kinds = args.includes("--order") ? ["swap", "rows", "alias", "stable", "four"]
    : args.includes("--sparse") ? [0, 1, 2, 3, 4, 16, 17, 64].map(n => "tail-" + n)
    : args.includes("--positions") ? ["first", "middle", "replace", "pair", "four"] : ["stable", "fresh", "shared", "replace"];
  for (const kind of kinds) {
    const run = (engine, ...flags) => Number(execFileSync(process.execPath,
      [import.meta.filename, engine, kind, ...flags], { encoding: "utf8" }));
    const rows = engines.map(engine => ({ engine, kind, threadMs: [], initialBytes: run(engine, "profile") }));
    for (let i = 0; i < 6; i++) {
      const offset = Math.floor(i / 2);
      const order = [...rows.slice(offset), ...rows.slice(0, offset)];
      for (const row of i % 2 ? order.reverse() : order) row.threadMs.push(run(row.engine));
    }
    for (const row of rows) {
      const times = row.threadMs.toSorted((a, b) => a - b);
      console.log(kind, row.engine, row.initialBytes, (times[2] + times[3]) / 2, times[0], times[5]);
    }
    results.push(...rows);
  }
  if (arg) writeFileSync(arg, JSON.stringify({ node: process.version, size, runs, results }, null, 2) + "\n");
}
