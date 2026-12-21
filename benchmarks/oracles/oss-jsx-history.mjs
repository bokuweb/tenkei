import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { runHistory } from "./history-vitest.mjs";

const verify = process.argv.includes("--check");
process.chdir(import.meta.dirname);
const dir = mkdtempSync("oss-jsx-run-");
const versionOf = name => JSON.parse(readFileSync("node_modules/" + name + "/package.json")).version;
const seed = 42;
const versions = Object.fromEntries(["@tanstack/oracles", "fast-check", "vitest"].map(name => [name, versionOf(name)]));
const report = {
  versions: { ...versions, ...JSON.parse(readFileSync("oss-jsx-deps/package.json")).dependencies },
  seed, path: "0", trials: [], timing: { node: process.version, arch: process.arch, platform: process.platform, runs: [] },
};
try {
  for (const id of ["count", "labels", "first", "last"]) {
    const noMargin = id === "first" || id === "last";
    const releases = noMargin ? ["paginate802", "paginate803"] : ["paginate800", "paginate801"];
    for (const version of releases) {
      const engines = ["tanstack", "tenkei"];
      const trials = {};
      for (let i = 0; i < (verify ? 1 : 5); i++) {
        for (const engine of engines) {
          const { wallMs, testMs, ...data } = runHistory({
            file: "oss-jsx-deps/paginate.test.mjs", dir, engine, version, id, seed,
          });
          const page = id === "last" ? 1 : 0;
          const broken = version === releases[0] && (id === "labels" || id === "last");
          const expected = noMargin ? [page + 1] : [1, 4, 5, 6];
          assert.deepEqual(data.input, {
            pageCount: noMargin ? 2 : 6, initialPage: noMargin ? page : 3,
            pageRangeDisplayed: 1, marginPagesDisplayed: noMargin ? 0 : 1,
          });
          assert.deepEqual(data.expected, expected);
          const actual = version === "paginate800" ? [1, 4, 4, 6] : broken ? "TypeError reading display" : expected;
          assert.deepEqual(data.actual, actual);
          assert.equal(data.status, broken ? "failed" : "passed");
          const trial = trials[engine] ??= { data, wallMs: [], testMs: [] };
          assert.deepEqual(data, trial.data);
          trial.wallMs.push(wallMs);
          trial.testMs.push(testMs);
        }
        engines.reverse();
      }
      for (const [engine, { data, wallMs, testMs }] of Object.entries(trials)) {
        report.trials.push({ id, version, engine, ...data });
        report.timing.runs.push({ id, version, engine, wallMs, testMs });
      }
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
if (verify) {
  const saved = JSON.parse(readFileSync("oss-jsx-history.json"));
  assert.deepEqual({ ...report, timing: null }, { ...saved, timing: null });
  console.log("Verified react-paginate #395 and #396");
} else {
  console.log(JSON.stringify(report, null, 2));
}
