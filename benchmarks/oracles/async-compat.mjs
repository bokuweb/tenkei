import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const suites = [
  {
    file: "within-turns-oracle.property.test.ts",
    control: "withinTurns", total: 13,
    history: "{ settles, rejects, turns }",
    sha256: "00e080704fe1ce1a8ba9c1642ff69e306a9cac9ba33d41e764be9ea8425a1218",
  },
  {
    file: "oracle-property-scheduler-oracle.property.test.ts",
    control: "scheduleFrom", total: 16,
    history: "{ tasks, choices }",
    sha256: "63aefd0f4bb57657050156b8aa84d49b7ee019cd78523cc93d35eee76007bd6b",
  },
];

export function asyncCompatibility(run, revision) {
  const results = {};
  for (const { file, control, total, history, sha256 } of suites) {
    const url = "https://raw.githubusercontent.com/TanStack/oracles/" + revision + "/packages/oracles/tests/" + file;
    const source = execFileSync("curl", ["-fsSL", "--retry", "3", url], { encoding: "utf8" });
    assert.equal(createHash("sha256").update(source).digest("hex"), sha256);
    const test = ".generated/" + file;
    const record = ".generated/" + control + ".json";
    const suite = { control, sha256 };
    results[file] = suite;
    const body = source
      .replaceAll(/'\.\.\/src\/(index\.js|oracle-property)'/g, "'@tanstack/oracles'")
      .replace(control + ",", "")
      .replace(", " + control + " } from", " } from")
      .replace(/(async function drive\w+\([\s\S]+?\n\) \{)/, "$1\n  inputs.push(inspect(" + history + ", { depth: null }))");
    let titles;
    for (const engine of ["tanstack", "tenkei"]) {
      const module = engine === "tanstack" ? "@tanstack/oracles" : resolve("../../npm/dist/npm/oracles.js");
      writeFileSync(test, `
import { ${control} as subject } from ${JSON.stringify(module)}
import { afterAll } from "vitest"
import { inspect } from "node:util"
import { writeFileSync } from "node:fs"
const inputs: string[] = []
let calls = 0
const ${control} = (...args) => { calls++; return subject(...args) }
afterAll(() => writeFileSync("${record}", JSON.stringify({ inputs, calls })))
${body}
`);
      rmSync(record, { force: true });
      const { tests } = run(engine, test);
      const { inputs, calls } = JSON.parse(readFileSync(record));
      assert.ok(calls > 0 && calls === inputs.length);
      assert.equal(tests.length, total);
      const names = tests.map(t => t.fullName);
      titles ??= names;
      assert.deepEqual(names, titles);
      const failed = tests.filter(t => t.status === "failed").map(t => t.title);
      suite[engine] = {
        total: tests.length, passed: tests.length - failed.length, failed, calls,
        inputsSHA256: createHash("sha256").update(JSON.stringify(inputs)).digest("hex"),
      };
    }
    assert.equal(suite.tanstack.inputsSHA256, suite.tenkei.inputsSHA256);
  }
  return results;
}
