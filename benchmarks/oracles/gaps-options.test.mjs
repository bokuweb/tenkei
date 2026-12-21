import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { parseArgs } from "./node_modules/@tanstack/oracles/oracle-gaps/args.mjs";
import { parseGapOptions } from "../../npm/dist/npm/gaps.js";

test("oracle-gaps parser accepts or refuses every public flag pair like 0.0.7", t => {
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
    "audit-reuse": ".25", daemon: null, "no-store": null, "stop-daemon": null, ordinary: null, help: null,
  };
  const names = Object.keys(values);
  const surface = JSON.parse(readFileSync(new URL("upstream-surface.json", import.meta.url)));
  assert.deepEqual(names.map(n => "--" + n).sort(), surface.commands["oracle-gaps"].helpFlags.required);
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
  let pairs = 0;
  for (const [i, name] of names.entries()) {
    for (const other of names.slice(i + 1)) {
      check({ [name]: values[name], [other]: values[other] }, !(name === "daemon" && other === "no-store"));
      pairs++;
    }
  }
  assert.equal(pairs, 276);
  for (const [name, bad] of Object.entries({
    seed: ["", "1.5", "9007199254740992"], "env-prefix": ["4bad", "a-b"], pool: ["invalid"],
    "audit-reuse": ["0", "1.01", "1e-1"], sample: ["0"], contexts: ["0"], "test-timeout": ["-1"],
    "hang-limit": ["0"], "first-limit": ["0"], "mutant-limit": ["0"],
  })) for (const value of bad) check({ [name]: value }, false);
});
