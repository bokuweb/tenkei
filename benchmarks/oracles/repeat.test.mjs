import { writeFileSync } from "node:fs";
import fc from "fast-check";
import { afterAll, beforeAll, test } from "vitest";
import qs from "qsfixed";

const local = process.env.ENGINE !== "tanstack";
const api = local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const runs = Number(process.env.REPEAT_RUNS);
const arbitrary = fc.integer({ min: 1, max: 999999 });
const rows = [];
let start;
beforeAll(() => { start = performance.now(); });
afterAll(() => writeFileSync(process.env.REPEAT_LOG, JSON.stringify({ suiteMs: performance.now() - start, rows })));

function register(side, target) {
  const id = side + "." + target;
  const row = { id, drivers: [], models: [], checks: 0, visits: 0 };
  rows.push(row);
  function flip(input, calls, role) {
    calls.push(input);
    if (side !== role || input !== target) return false;
    return ++row.visits % 2 === 0;
  }
  api.oracleProperty({
    id,
    law: { statement: "Query parameters match regardless of order", authority: "qs.parse", limits: "integer IDs" },
    ...(process.env.REPEAT_FIRST && { repeatFirst: Number(process.env.REPEAT_FIRST) }),
    histories: { arbitrary: local ? api.fastCheckCampaign(p => fc.sample(arbitrary, p)) : arbitrary, runs, fixedSeeds: [] },
    driver(input, observe) {
      const reverse = flip(input, row.drivers, "driver");
      observe("query", qs.stringify(reverse ? { page: 1, id: input } : { id: input, page: 1 }));
    },
    model(input) {
      return flip(input, row.models, "model") ? "page=1&id=" + input : "id=" + input + "&page=1";
    },
    check(_, trace, expected) {
      row.checks++;
      return api.differs("query", id, qs.parse(trace[0].value), qs.parse(expected)) ?? api.pass;
    },
  }, (name, body, timeout) => test(name, body, timeout));
}
register("clean", 0);
if (runs === 6) {
  for (const side of ["driver", "model"]) {
    for (const target of fc.sample(arbitrary, { seed: 0, numRuns: runs })) register(side, target);
  }
}
