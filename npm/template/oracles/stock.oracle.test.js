import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after } from "node:test";
import { arbitrary, differs, oracleProperty, pass, quintChecks } from "tenkei/oracles";
import drive from "./driver.js";

const id = "stock.no_oversell";
const mode = process.env.TENKEI_RUST;
if (mode === "prove" && !process.env.TENKEI_NATIVE) {
  throw new Error("Set TENKEI_NATIVE to the absolute path of the native Tenkei binary");
}

function dispatch(command) {
  try {
    return drive(command);
  } catch (error) {
    if (error instanceof Error && error.message === "Unknown stock command") return "unknown";
    throw error;
  }
}

function rustDriver() {
  let dir;
  after(() => {
    if (dir) rmSync(dir, { recursive: true, force: true });
  });
  return () => {
    if (!dir) {
      dir = mkdtempSync(join(tmpdir(), "tenkei-stock-"));
      execFileSync("rustc", ["--edition=2021", "stock.rs", "-o", join(dir, "stock")]);
    }
    let remaining = 0;
    return command => {
      const result = execFileSync(join(dir, "stock"), [command, String(remaining)], { encoding: "utf8" });
      const observation = JSON.parse(result);
      remaining = observation.remaining;
      return observation;
    };
  };
}

const { checks, rustChecks, receipt } = await quintChecks({
  id,
  source: process.env.TENKEI_QUINT === "live"
    ? { spec: "stock.qnt", test: "reserveTest" }
    : { trace: readFileSync("stock.itf.json", "utf8") },
  capture: process.env.TENKEI_RECORD_DIR
    ? { mode: "node", directory: process.env.TENKEI_RECORD_DIR }
    : undefined,
  createDriver: mode === "run" || mode === "prove" ? rustDriver() : () => dispatch,
  proof: mode === "prove"
    ? { request: "proof/request.json", tenkei: process.env.TENKEI_NATIVE, wholeCrate: true }
    : undefined,
});
if (mode === "prove" && receipt?.status !== "crate_verified") {
  throw new Error("Expected a direct Anneal crate receipt for the reservation policy");
}
if (rustChecks.length) console.table(rustChecks);

oracleProperty({
  ...checks,
  id,
  owns: ["driver.js"],
  law: {
    statement: "Only the first reservation succeeds.",
    authority: "stock.qnt",
    invariants: ["noOversell"],
    modelCheck: { step: "reserve", maxSteps: 3 },
    limits: "One unit and two attempts. The optional Rust proof covers only proof/lib.rs.",
  },
  calibrations: [{
    name: "accepting a second reservation",
    law: id,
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
    authority: "driver.js",
    limits: "One invalid command before a reservation.",
  },
  owns: ["driver.js"],
  histories: {
    arbitrary: arbitrary.string().filter(text => text !== "start" && text !== "reserve"),
    runs: 20,
    fixedSeeds: [17],
    fixed: [{ name: "empty command", history: "" }],
  },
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
    history: { fixed: "empty command" },
    corrupt: trace => trace.map(o => o.checkpoint === "invalid" ? { ...o, value: "ok" } : o),
  }],
});
