import drive from "../../npm/template/driver.js";
import { expect, test } from "vitest";
import * as upstream from "@tanstack/oracles";
import * as route from "@tanstack/oracles/route";
import * as tenkei from "tenkei/oracles";
import * as tenkeiRoute from "tenkei/oracles/route";
import { differs, pass, oracleProperty, quintChecks } from "tenkei/oracles";

test("preserves upstream exports", () => {
  for (const [name, value] of Object.entries(upstream)) expect(Reflect.get(tenkei, name)).toBe(value);
  for (const [name, value] of Object.entries(route)) expect(Reflect.get(tenkeiRoute, name)).toBe(value);
});

function dispatch(command: unknown) {
  try {
    return drive(command);
  } catch (error) {
    if (error instanceof Error && error.message === "Unknown stock command") return "unknown";
    throw error;
  }
}

const { checks, receipt, rustChecks } = await quintChecks({
  id: "stock.no_oversell",
  source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
  proof: process.env.ANNEAL_REQUEST ? {
    request: process.env.ANNEAL_REQUEST,
    tenkei: "target/debug/tenkei",
  } : undefined,
  createDriver: () => dispatch,
});

test("records the proof scope when requested", () => {
  expect(rustChecks).toEqual(receipt ? [{
    backend: "anneal", subject: "direct_request", status: receipt.status, detail: JSON.stringify(receipt.scope),
  }] : []);
  expect(receipt?.status).toBe(process.env.ANNEAL_REQUEST ? "selected_unit_verified" : undefined);
});

oracleProperty({
  ...checks,
  id: "stock.no_oversell",
  law: {
    statement: "Only the first reservation succeeds.",
    authority: "npm/template/stock.qnt",
    limits: "One unit and two attempts. The optional proof covers the Rust sold_out_remaining function only.",
  },
  owns: ["npm/template/driver.js"],
  calibrations: [{
    name: "accepting a second reservation",
    law: "stock.no_oversell",
    difference: "/accepted",
    history: { enumerated: 0 },
    corrupt: observations => observations.map(item => item.checkpoint === "2"
      ? { ...item, value: { accepted: true, remaining: 0 } } : item),
  }],
});

oracleProperty({
  id: "stock.unknown",
  law: {
    statement: "An unknown command is rejected without consuming the last unit.",
    authority: "npm/template/driver.js",
    limits: "One invalid command before a reservation.",
  },
  owns: ["npm/template/driver.js"],
  histories: { enumerated: ["other"] },
  label: () => "unknown command",
  model: () => ["unknown", { accepted: true, remaining: 0 }],
  driver: (command, observe) => {
    dispatch("start");
    observe("invalid", dispatch(command));
    observe("reserve", dispatch("reserve"));
  },
  check: (_, trace, expected) =>
    differs("invalid", "stock.unknown", trace[0]?.value, expected[0])
    ?? differs("reserve", "stock.unknown", trace[1]?.value, expected[1])
    ?? pass,
  calibrations: [{
    name: "accepting an unknown command",
    law: "stock.unknown",
    history: { enumerated: 0 },
    corrupt: trace => trace.map(o => o.checkpoint === "invalid" ? { ...o, value: "ok" } : o),
  }],
});
