import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { loadTenkei } from "../npm/dist/npm/node.js";

const cli = fileURLToPath(new URL("../npm/cli.js", import.meta.url));
const api = new URL("../npm/dist/npm/oracles.js", import.meta.url).href;
const cwd = mkdtempSync(join(tmpdir(), "verification-"));
const write = (file, text) => writeFileSync(join(cwd, file), text);
const read = file => readFileSync(join(cwd, file), "utf8");
const git = (...args) => execFileSync("git", args, { cwd });
function run(status, ...args) {
  const result = spawnSync(process.execPath, [cli, ...args], { cwd, encoding: "utf8" });
  assert.equal(result.status, status, result.stdout + result.stderr);
  return result.stdout + result.stderr;
}
function verify(status, ...args) {
  return JSON.parse(run(status, "verify-laws", "--json", ...args));
}

const law = `
import { arbitrary, oracleProperty, pass, violation } from "${api}";
let calls = 0;
oracleProperty({
  id: "orders", law: { statement: "Keep stock", authority: "stock.qnt", limits: "one item", invariants: ["stock"] },
  owns: ["driver.js"],
  histories: { arbitrary: arbitrary.integer({ min: 0, max: 100 }), runs: 10, states: ["open"] },
  driver: (n, observe) => { observe("stock", n); observe("reach", "open"); },
  model: n => n,
  check: (n, trace) => trace[0].value === n ? pass : violation("stock", "quantity", "orders"),
  calibrations: [{ name: "wrong quantity", law: "orders", corrupt: () => [{checkpoint: "stock", value: -1}] }],
});
`;
const test = "orders.oracle.test.mjs";
try {
  write("driver.js", "export const price = n => n + 1;");
  write("stock.qnt", "module stock { val stock = true }");
  write(test, law);
  verify(0, "--strict", "--update");
  git("init", "-q");
  git("add", "laws.json");
  git("-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "-qm", "reviewed");
  const base = verify(0, "--base", "HEAD", "--strict", "--report", "first.json");
  assert.equal(base.checks.contract.detail.histories, 10);
  assert.equal(base.checks.determinism.detail.processes, 2);
  assert.deepEqual(verify(0, "--base", "HEAD", "--strict", "--previous", "first.json").changed, []);
  assert.match(verify(1, "--require", "kani").errors[0].message, /did not run kani/);
  const baseline = read("laws.json");
  for (const field of ["invariants", "owns", "states", "calibrations", "checkpoints"]) {
    const rows = JSON.parse(baseline);
    rows[0][field] = [];
    write("laws.json", JSON.stringify(rows));
    const diff = verify(1, "--compare-only", "--base", "HEAD");
    assert.equal(diff.checks.baseline.detail.changes[0].field, field);
  }
  write("laws.json", baseline);
  write(test, law.replace("runs: 10", "runs: 2"));
  assert.match(verify(1).errors[0].message, /Law manifest mismatch/);
  verify(0, "--update");
  const change = verify(1, "--base", "HEAD").checks.baseline.detail;
  assert.equal(change.changes[0].field, "histories");
  verify(0, "--base", "HEAD", "--approve", change.approval);
  write("stock.qnt", "module stock { val stock = false }");
  verify(0, "--update");
  verify(1, "--base", "HEAD", "--approve", change.approval);
  write("stock.qnt", "module stock { val stock = true }");
  write("laws.json", baseline);
  write(test, law.replace('observe("stock", n)', 'observe("stock", n); observe("audit", n === 2 ? ++calls : 0)')
    .replace('arbitrary: arbitrary.integer({ min: 0, max: 100 }), runs: 10', 'enumerated: [1, 2]'));
  assert.match(verify(1, "--update", "--strict").errors[0].message, /path 1 was nondeterministic in observations step 1/);
  write(test, law.replace('observe("stock", n)', 'observe("stock", n); observe("worker", process.pid)'));
  assert.match(verify(1, "--update", "--strict").errors[0].message, /Nondeterministic observations .*step 1/);
  assert.equal(read("laws.json"), baseline);

  const bug = law.replace('observe("stock", n)', 'observe("stock", n >= 2 ? -1 : n)');
  write(test, bug);
  const failure = verify(1).failures[0];
  const item = JSON.parse((await loadTenkei()).parseRegressionCase(read(failure.artifact)));
  assert.equal(item.reduced, 2);
  assert.equal(item.witness.checkpoint, "stock");
  run(0, "promote", failure.artifact);
  run(0, "promote", failure.artifact);
  assert.equal(readdirSync(join(cwd, "regressions")).length, 1);
  const fixedGenerator = text => text.replace("integer({ min: 0, max: 100 })", "constant(1)");
  write(test, fixedGenerator(bug));
  assert.match(run(1, "replay-case", failure.artifact), /stock: quantity/);
  assert.equal(verify(1).errors[0].stage, "regressions");
  write(test, fixedGenerator(bug).replace('"quantity"', '"another fault"'));
  assert.match(run(2, "replay-case", failure.artifact), /Different failure/);
  write(test, fixedGenerator(law));
  run(0, "replay-case", failure.artifact);
  assert.equal(verify(0, "--strict", "--require", "regressions").checks.regressions.detail.cases.length, 1);
  git("add", "regressions");
  git("-c", "user.email=test@example.org", "-c", "user.name=Test", "commit", "-qm", "protected input");
  rmSync(join(cwd, "regressions"), { recursive: true });
  assert.equal(verify(1, "--base", "HEAD").checks.baseline.detail.changes[0].field, "regression");
  console.log("Verified base review, strict histories, portable failure, repair and regression.");
} finally {
  rmSync(cwd, { recursive: true, force: true });
}

const parent = mkdtempSync(join(tmpdir(), "audit-"));
try {
  const pkg = mkdtempSync(join(parent, "app-"));
  writeFileSync(join(pkg, "price.mjs"), "export const total = n => n + 1;");
  const reads = policy => writeFileSync(join(pkg, "price.test.mjs"), `
    import { test } from "node:test";
    import assert from "node:assert/strict";
    import { readFileSync } from "node:fs";
    import { execFileSync } from "node:child_process";
    import { total } from "./price.mjs";
    test("price", () => assert.ok(total(3) === 4 || ${policy} === "ignore"));
  `);
  function audit(status, ...args) {
    const result = spawnSync(process.execPath, [cli, "oracle-gaps", "--ordinary", "--seed", "42",
      "--test", "price.test.mjs", "--source", "price.mjs", "--only", "binary", ...args], { cwd: pkg, encoding: "utf8" });
    assert.equal(result.status, status, result.stdout + result.stderr);
    return JSON.parse(readFileSync(join(pkg, "gaps/results.json"), "utf8"));
  }
  reads('readFileSync("../policy", "utf8")');
  for (const [policy, outcome] of [["enforce", "killed"], ["ignore", "survived"]]) {
    writeFileSync(join(parent, "policy"), policy);
    assert.equal(audit(0, "--store").results[0].outcome, outcome);
    assert.equal(audit(0, "--store").evidence.reused, 1);
  }
  // No hook sees what another process reads outside the package.
  reads('execFileSync(process.execPath, ["-p", "fs.readFileSync(\'../policy\', \'utf8\')"], { encoding: "utf8" }).trim()');
  writeFileSync(join(parent, "policy"), "enforce");
  assert.equal(audit(0).options.noStore, true);
  assert.equal(audit(0, "--store").results[0].outcome, "killed");
  assert.equal(audit(0, "--store").evidence.reused, 1);
  writeFileSync(join(parent, "policy"), "ignore");
  const mismatch = audit(2, "--audit-reuse", "1");
  assert.equal(mismatch.provisional, true);
  assert.equal(mismatch.evidence.mismatches.length, 1);
  assert.equal(mismatch.results[0].outcome, "survived");
  assert.equal(audit(0, "--store", "--input", "../policy").results[0].outcome, "survived");
  writeFileSync(join(parent, "policy"), "enforce");
  assert.equal(audit(0, "--store", "--input", "../policy").results[0].outcome, "killed");
  console.log("Detected stale evidence and tracked an external policy across changes.");
} finally {
  rmSync(parent, { recursive: true, force: true });
}
