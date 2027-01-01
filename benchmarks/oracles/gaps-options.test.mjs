import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { parseArgs } from "./node_modules/oracles9/oracle-gaps/args.mjs";
import { parseGapOptions } from "../../npm/dist/npm/gaps.js";

test("oracle-gaps parser accepts or refuses every public flag pair and triple like 0.0.9", t => {
  const pkg = mkdtempSync(join(import.meta.dirname, "args-"));
  t.after(() => rmSync(pkg, { recursive: true, force: true }));
  for (const name of ["package.json", "vitest.mjs", "tsconfig.json", "item.ts"]) writeFileSync(join(pkg, name), "{}");
  mkdirSync(join(pkg, "mutants"));
  writeFileSync(join(pkg, "results.json"), JSON.stringify({
    options: { pkg }, provisional: false, results: [{ key: "item.ts#1", outcome: "survived" }],
  }));
  const values = {
    package: pkg, source: "item.ts", "env-prefix": "CHECK", seed: "42", contexts: "2", sample: "1",
    "test-timeout": "100", "hang-limit": "2000", "first-limit": "1", "mutant-limit": "2",
    mutants: join(pkg, "mutants"), out: join(pkg, "out"), only: "condition", "gaps-of": pkg,
    "diff-base": "HEAD", pool: "threads", config: "vitest.mjs", tsconfig: "tsconfig.json",
    "audit-reuse": ".25", daemon: null, "no-store": null, "stop-daemon": null, ordinary: null, "no-mutants": null, help: null,
  };
  const names = Object.keys(values);
  const surface = JSON.parse(readFileSync(new URL("upstream-surface.json", import.meta.url)));
  // The recorded surface is 0.0.7. 0.0.9 adds one flag and makes --source optional.
  assert.deepEqual(names.filter(n => n !== "no-mutants").map(n => "--" + n).sort(), surface.commands["oracle-gaps"].helpFlags.required);
  const check = (flags, expected) => {
    const args = Object.entries({ package: pkg, source: "item.ts", ...flags })
      .map(([name, value]) => "--" + name + (value === null ? "" : "=" + value));
    for (const parse of [parseArgs, parseGapOptions]) {
      const run = () => parse(args);
      if (expected) assert.doesNotThrow(run, args.join(" "));
      else assert.throws(run, error => error instanceof Error && !(error instanceof TypeError), args.join(" "));
    }
  };
  for (const parse of [parseArgs, parseGapOptions]) {
    assert.equal(parse(["--package", pkg, "--source", "item.ts", "--seed", "-42"]).seed, "-42");
  }
  for (const parse of [parseArgs, parseGapOptions]) assert.doesNotThrow(() => parse(["--package", pkg]));
  // The default depends on the machine, so compare it with upstream on the same one.
  const bare = ["--package", pkg, "--source", "item.ts"];
  assert.equal(Number(parseGapOptions(bare).contexts), parseArgs(bare).contexts);
  // package and source are always required. Count the distinct invocations too.
  const seen = new Set();
  function compare(selected) {
    const flags = Object.fromEntries(selected.map(name => [name, values[name]]));
    const key = JSON.stringify({ package: pkg, source: "item.ts", ...flags });
    if (seen.has(key)) return;
    seen.add(key);
    check(flags, !(selected.includes("daemon") && selected.includes("no-store")));
  }
  let pairs = 0;
  let triples = 0;
  for (let i = 0; i < names.length; i++) {
    for (let j = i + 1; j < names.length; j++) {
      compare([names[i], names[j]]);
      pairs++;
      for (const third of names.slice(j + 1)) {
        compare([names[i], names[j], third]);
        triples++;
      }
    }
  }
  assert.deepEqual([pairs, triples, seen.size], [300, 2300, 2048]);
  for (const [name, bad] of Object.entries({
    seed: ["", "1.5", "9007199254740992"], "env-prefix": ["4bad", "a-b"], pool: ["invalid"],
    "audit-reuse": ["0", "1.01", "1e-1"], sample: ["0"], contexts: ["0"], "test-timeout": ["-1"],
    "hang-limit": ["0"], "first-limit": ["0"], "mutant-limit": ["0"],
  })) for (const value of bad) check({ [name]: value }, false);
});

test("Rust reproduces the pinned survey across several sources", async () => {
  const { keyAndSelect } = await import("./node_modules/@tanstack/oracles/oracle-gaps/report.mjs");
  const { loadTenkei } = await import("../../npm/dist/npm/node.js");
  const wasm = await loadTenkei();
  for (const sample of [1, 3, 100]) {
    using survey = new wasm.OracleSurvey();
    const sources = ["z", "b", "a", "empty", "c"];
    const mutants = [];
    const selected = [];
    for (const [i, length] of [15, 1, 8, 0, 64].entries()) {
      const source = sources[i];
      const edits = Array.from({ length }, (_, id) => ({ source, id }));
      mutants.push(...edits);
      const order = Uint32Array.from(edits, (_, index) => index);
      survey.shuffle(order);
      selected.push(...Array.from(order.subarray(0, sample), index => edits[index]));
    }
    assert.deepEqual(selected, keyAndSelect(mutants, { sources, sample }));
  }
});
