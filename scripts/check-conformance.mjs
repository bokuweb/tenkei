import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { checkConformance, loadTenkei } from "tenkei";
import { quintConformance } from "tenkei/oracles";

const wasm = await loadTenkei();
const trace = readFileSync("npm/template/stock.itf.json", "utf8");
const steps = JSON.parse(wasm.parseTrace(trace));
const dir = mkdtempSync(join(tmpdir(), "tenkei-conformance-"));
function invoke(code, ...args) {
  const result = spawnSync(process.execPath, ["npm/cli.js", ...args], { encoding: "utf8" });
  assert.equal(result.status, code, result.stderr + result.stdout);
  return code === 2 ? result.stderr : result.stdout;
}
function cli(code, ...args) {
  const output = invoke(code, "conform", "quantity", ...args);
  return code === 2 ? output : JSON.parse(output);
}

try {
  const fixture = "npm/template/stock.itf.json";
  const stalled = join(dir, "stalled.mjs");
  writeFileSync(stalled, "export default async () => new Promise(() => {});");
  assert.match(invoke(2, "replay", "stock", fixture, stalled), /did not finish/);
  assert.match(cli(2, stalled, "--trace", fixture), /did not finish/);
  for (const command of ["capture", "capture-node"]) {
    const output = join(dir, command + ".json");
    assert.match(invoke(2, command, "stock", fixture, stalled, output), /did not finish/);
    assert.equal(existsSync(output), false);
    invoke(0, command, "stock", fixture, "npm/template/driver.js", output);
    const recording = readFileSync(output, "utf8");
    assert.equal(JSON.parse(recording).law, "stock");
    assert.match(invoke(2, "offline", output, stalled), /did not finish/);
    assert.match(invoke(2, command, "stock", fixture, stalled, output), /EEXIST/);
    assert.equal(readFileSync(output, "utf8"), recording);
  }

  const replaced = join(dir, "replaced.json");
  writeFileSync(stalled, `
    import { renameSync, writeFileSync } from "node:fs";
    const output = process.argv.at(-1);
    renameSync(output, output + ".moved");
    writeFileSync(output, "replacement");
    process.exit(0);
  `);
  assert.match(invoke(2, "capture-node", "stock", fixture, stalled, replaced), /did not finish/);
  assert.equal(readFileSync(replaced, "utf8"), "replacement");

  const verify = (code, ...args) => {
    const result = spawnSync(process.execPath, [resolve("npm/cli.js"), "verify-laws", "--json", ...args],
      { cwd: dir, encoding: "utf8" });
    assert.equal(result.status, code, result.stdout + result.stderr);
    return JSON.parse(result.stdout);
  };
  const git = (...args) => execFileSync("git", args, { cwd: dir });
  const api = new URL("../npm/dist/npm/oracles.js", import.meta.url).href;
  writeFileSync(join(dir, "stock.qnt"), readFileSync("npm/template/stock.qnt"));
  writeFileSync(join(dir, "driver.mjs"), readFileSync("npm/template/driver.js"));
  writeFileSync(join(dir, "stock.oracle.test.mjs"), `
    import { readFileSync } from "node:fs";
    import { oracleProperty, quintChecks } from "${api}";
    import drive from "./driver.mjs";
    const id = "stock";
    const { checks } = await quintChecks({
      id, source: { trace: readFileSync("trace.json", "utf8") },
      createDriver: () => command => drive(command === "retry" ? "reserve" : command),
    });
    oracleProperty({ ...checks, id, owns: ["driver.mjs"],
      law: { statement: "Sell once", authority: "stock.qnt", limits: "two attempts" } });
  `);
  const saved = join(dir, "trace.json");
  writeFileSync(saved, trace);
  verify(0, "--strict", "--update");
  git("init", "-q");
  git("add", "laws.json");
  git("-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "-qm", "reviewed");
  verify(0, "--strict", "--require", "conformance", "--base", "HEAD");
  const swapped = JSON.parse(trace);
  swapped.states.at(-1).command = "retry";
  writeFileSync(saved, JSON.stringify(swapped));
  const lost = verify(1, "--strict", "--require", "conformance");
  assert.equal(lost.checks.contract.detail.changed[0].field, "conformance.transitionIds");
  verify(0, "--strict", "--update");
  const review = verify(1, "--base", "HEAD").checks.baseline.detail;
  assert.equal(review.changes[0].field, "conformance.transitionIds");
  verify(0, "--base", "HEAD", "--approve", review.approval);

  // Both sold-out commands are self-loops with identical observations.
  const ordered = JSON.parse(trace);
  const soldOut = ordered.states.at(-1);
  ordered.states.push({ ...soldOut, "#meta": { index: 3 }, command: "retry" },
    { ...soldOut, "#meta": { index: 4 }, command: "reserve" });
  writeFileSync(saved, JSON.stringify(ordered));
  verify(0, "--strict", "--update");
  git("add", "laws.json");
  git("-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "-qm", "ordered");
  ordered.states[3].command = "reserve";
  ordered.states[4].command = "retry";
  writeFileSync(saved, JSON.stringify(ordered));
  const reordered = verify(1, "--strict", "--require", "conformance");
  assert.deepEqual(reordered.checks.contract.detail.changed.map(c => c.field), ["conformance.historyIds"]);
  verify(0, "--strict", "--update");
  const delta = verify(1, "--base", "HEAD").checks.baseline.detail.changes;
  assert.deepEqual(delta.map(c => c.field), ["conformance.historyIds"]);

  const inventory = ["examples/oracles/inventory.mjs", "--spec", "examples/oracles/inventory.qnt", "--main", "inventory",
    "--action", "reserve", "--action", "release", "--max-steps", "3"];
  const all = cli(0, ...inventory);
  assert.equal(all.histories, 8);
  assert.equal(all.matched, 8);
  assert.equal(all.states.matched, 2);
  assert.equal(all.transitions.matched, 4);
  assert.match(cli(2, ...inventory, "--limit", "7"), /exceed the history limit/);
  assert.match(cli(2, ...inventory, "--action", "reserve"), /distinct action names/);

  const stock = "npm/template/driver.js";
  const fromSpec = ["--spec", "npm/template/stock.qnt"];
  const simulated = cli(0, stock, ...fromSpec, "--step", "reserve", "--samples", "3", "--max-steps", "3");
  assert.equal(simulated.model, "not_run");
  assert.equal(simulated.histories, 3);
  assert.equal(simulated.transitions.total, 3);
  assert.equal(cli(0, stock, ...fromSpec, "--test", "reserveTest").transitions.total, 2);

  const prefix = JSON.parse(trace);
  prefix.states.pop();
  const partial = join(dir, "prefix.json");
  writeFileSync(partial, JSON.stringify(prefix));
  const incomplete = cli(1, stock, "--trace", partial, "--reference", "npm/template/stock.itf.json");
  assert.equal(incomplete.matched, 1);
  assert.equal(incomplete.divergences.length, 0);
  assert.equal(incomplete.transitions.missing.length, 1);
  assert.equal(incomplete.transitions.missing[0].to.accepted, false);
  assert.deepEqual(incomplete.transitions.unexpected, []);

  const calls = [];
  const wrong = await quintConformance({
    law: "reserve", source: { traces: [trace, trace] },
    createDriver() {
      const history = calls.push(0) - 1;
      return () => {
        const step = calls[history]++;
        if (history === 0 && step === 1) return { remaining: -1, accepted: true };
        return steps[step].expected;
      };
    },
  });
  assert.deepEqual(calls, [2, 3]);
  assert.equal(wrong.histories, 2);
  assert.equal(wrong.matched, 1);
  assert.equal(wrong.divergences[0].mismatch.path, "/remaining");
  assert.equal(wrong.divergences[0].mismatch.step, 1);
  assert.equal(wrong.transitions.unexpected.length, 1);
  assert.equal(wrong.states.unexpected.length, 1);
  assert.equal(wrong.transitions.missing.length, 0);

  const unsupported = await checkConformance(wasm, {
    law: "stock", histories: [steps],
    createDriver() {
      let initial = true;
      return async () => {
        if (!initial) throw Error("Unsupported operation");
        initial = false;
        return steps[0].expected;
      };
    },
  });
  assert.equal(unsupported.matched, 0);
  assert.equal(unsupported.divergences[0].driverError, "Unsupported operation");
  assert.equal(unsupported.divergences[0].mismatch.step, 1);
  assert.deepEqual(unsupported.divergences[0].command, steps[1].command);

  const shared = {};
  const copied = await checkConformance(wasm, {
    law: "stock", histories: [steps],
    createDriver() {
      let i = 0;
      return () => Object.assign(shared, steps[i++].expected);
    },
  });
  assert.equal(copied.matched, 1);
  await assert.rejects(quintConformance({
    law: "stock", source: { traces: [trace, "invalid"] },
    createDriver: () => { throw Error("driver was invoked before validation"); },
  }), /expected value/);
  await assert.rejects(checkConformance(wasm, {
    law: "stock", histories: [steps], createDriver: () => () => undefined,
  }), /non-JSON/);
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const seen = join(dir, "seen.json");
  const view = (...args) => spawnSync(process.execPath,
    ["npm/cli.js", "conform", "stock", ...args, "--view"], { encoding: "utf8", env: { ...process.env, PATH: bin } });
  const missingViewer = view("npm/template/driver.js", "--trace", fixture);
  assert.equal(missingViewer.status, 0, missingViewer.stderr);
  assert.match(missingViewer.stderr, /fukan command on PATH/);
  writeFileSync(join(bin, "fukan"), `#!${process.execPath}
    const fs = require("node:fs");
    const [command, ...args] = process.argv.slice(2);
    const read = flag => args.flatMap((arg, i) => arg === flag ? [JSON.parse(fs.readFileSync(args[i + 1], "utf8"))] : []);
    fs.writeFileSync(${JSON.stringify(seen)}, JSON.stringify({ command, traces: read("--trace"), references: read("--reference"), report: read("--report")[0] }));
    console.log("address");
    process.exit(9);
  `, { mode: 0o755 });
  const wrongDriver = join(dir, "wrong.mjs");
  writeFileSync(wrongDriver, "export default () => ({ remaining: 5, accepted: true });");
  const violation = join(dir, "violation.json");
  writeFileSync(violation, JSON.stringify({ status: "violated", counterexample: JSON.parse(trace) }));
  for (const source of [["--trace", fixture, "--trace", fixture], ["--counterexample", violation]]) {
    const viewed = view(wrongDriver, ...source, "--reference", fixture);
    assert.equal(viewed.status, 1, viewed.stderr);
    assert.match(viewed.stderr, /address/);
    const { command, traces, references, report } = JSON.parse(readFileSync(seen, "utf8"));
    assert.deepEqual(references, [JSON.parse(trace)]);
    assert.equal(command, "open");
    assert.deepEqual(report, JSON.parse(viewed.stdout));
    assert.equal(traces.length, report.histories);
    for (const { history, command, mismatch } of report.divergences) {
      assert.deepEqual(JSON.parse(wasm.parseTrace(JSON.stringify(traces[history])))[mismatch.step].command, command);
    }
  }
  console.log("Checked all eight action paths, seeded traces, a missing edge and divergent first responses.");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
