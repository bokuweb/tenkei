import drive from "../../npm/template/driver.js";
import { expect, test } from "vitest";
import * as upstream from "@tanstack/oracles";
import * as route from "@tanstack/oracles/route";
import * as tenkei from "tenkei/oracles";
import * as tenkeiRoute from "tenkei/oracles/route";
import { oracleProperty, quintChecks } from "tenkei/oracles";

test("preserves upstream exports", () => {
  for (const [name, value] of Object.entries(upstream)) expect(Reflect.get(tenkei, name)).toBe(value);
  for (const [name, value] of Object.entries(route)) expect(Reflect.get(tenkeiRoute, name)).toBe(value);
});

const { checks, receipt } = await quintChecks({
  id: "stock.no_oversell",
  source: { spec: "npm/template/stock.qnt", test: "reserveTest" },
  proof: process.env.ANNEAL_REQUEST ? {
    request: process.env.ANNEAL_REQUEST,
    tenkei: "target/debug/tenkei",
  } : undefined,
  createDriver: () => drive,
});

test("records the proof scope when requested", () => {
  expect(receipt?.status).toBe(process.env.ANNEAL_REQUEST ? "selected_unit_verified" : undefined);
});

oracleProperty({
  ...checks,
  id: "stock.no_oversell",
  law: {
    statement: "Only the first reservation succeeds.",
    authority: "npm/template/stock.qnt",
    limits: "One unit and two attempts. The optional proof covers the standalone zero function only.",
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
