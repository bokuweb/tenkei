import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { runGaps } from "../../npm/gaps.ts";
import { test } from "node:test";
import { loadTenkei } from "../../npm/node.ts";

const wasm = await loadTenkei();
function analyze(source: string) {
  return JSON.parse(wasm.analyzeOracleSource("orders.oracle.test.ts", source));
}

test("the mutation plan addresses executable TypeScript by UTF-8 byte range", () => {
  const source = [
    'type Result = true | false;',
    'const name = "在庫 > 0"; // if (true) return false',
    'export function available(n: number): Result { return n > 0; }',
  ].join("\n");
  const { edits } = analyze(source);
  assert.ok(edits.length > 0);
  const body = Buffer.from(source);
  for (const edit of edits) {
    assert.equal(edit.line, 3);
    assert.equal(body.subarray(edit.start, edit.end).toString(), edit.original);
    assert.notEqual(edit.original, edit.replacement);
  }
  assert.ok(edits.some((edit: { replacement: string }) => edit.replacement.includes(">=")));
  assert.throws(() => analyze("export const invalid = ;"), /orders\.oracle\.test\.ts/);
});

test("lint rejects disabled tests, ambient model inputs, uncontrolled seeds and unguarded probes", () => {
  for (const source of [
    'test.only("focused", () => pass)',
    'test("disabled", { skip: true }, () => pass)',
    'it("empty", () => {})',
    'oracleProperty({ model: () => Math.random() })',
    'oracleProperty({ check() { return new Date() } })',
    'oracleProperty({ predict: () => process.env.DEV })',
    'oracleProperty({ reached: () => setTimeout(f, 1) })',
    'oracleProperty({ histories: { runs: 0 } })',
    'const config = { seed: undefined }',
    'oracleFixedSeed(Date.now())',
    'fc.check(property)',
    '// eslint-disable-next-line oracle/pure-model\nconst x = 1',
    'globalThis.__oracleProbe?.("stock#valid", valid)',
  ]) assert.ok(analyze(source).issues.length > 0, source);

  const allowed = [
    'oracleProperty({ model: () => 1, driver: () => Date.now() });',
    'const text = "test.skip()"; // Math.random()',
    'function record(valid: boolean) {',
    '  const probing = typeof process === "undefined" ? false : process.env.NODE_ENV !== "production";',
    '  probing && globalThis.__oracleProbe?.("stock#valid", valid);',
    '}',
  ].join("\n");
  assert.deepEqual(analyze(allowed).issues, []);
});

test("a kill requires the same failure on the same route in both runs", () => {
  const witness = {
    file: "orders.oracle.test.ts", id: "stock", law: "no_oversell", seed: 42, path: "0:1",
    unit: "generated", checkpoint: "reserve", difference: "/accepted",
  };
  const run = { passed: false, loaded: true, timeout: false, failures: [witness] };
  function judge(first: typeof run, second = first) {
    return JSON.parse(wasm.judgeOracleMutation(JSON.stringify([first, second])));
  }
  assert.deepEqual(judge(run), { outcome: "killed", laws: ["no_oversell"], evidence: [witness] });
  for (const key of Object.keys(witness)) {
    const changed = { ...witness, [key]: key === "seed" ? 123 : "other" };
    const result = judge(run, { ...run, failures: [changed] });
    assert.equal(result.outcome, "nondeterministic", key);
    assert.deepEqual(result.laws, []);
  }
  assert.equal(judge(run, { ...run, failures: [witness, witness] }).outcome, "nondeterministic");
  assert.equal(judge({ ...run, loaded: false }).outcome, "unreached");
  assert.equal(judge(run, { ...run, timeout: true }).outcome, "timeout");
  assert.equal(judge({ ...run, failures: [] }).outcome, "invalid");
  assert.equal(judge({ ...run, passed: true, failures: [] }).outcome, "survived");
});

test("mutations remove effects, values and individual fields without breaking syntax", () => {
  const source = "function run() { save(); const count = read?.(); return { count, id: 1, }; }";
  const { edits } = analyze(source);
  for (const [operator, original] of [
    ["delete-call", "save();"], ["value-undefined", "read?.()"],
    ["field-drop", "count"], ["field-drop", "id: 1"],
  ]) {
    const edit = edits.find((item: typeof edits[number]) => item.operator === operator && item.original === original);
    assert.ok(edit, original);
    analyze(source.slice(0, edit.start) + edit.replacement + source.slice(edit.end));
  }
});

test("a missing optional callback can disable a default guard", () => {
  const { edits } = analyze("const blocked = probe?.(present) ?? present;");
  assert.ok(edits.some((edit: { replacement: string }) => edit.replacement === "((probe?.(present)) && (present))"));
});

test("project checks detect incompatible consumers behind re-exports and path aliases", async t => {
  const pkg = mkdtempSync(join(import.meta.dirname, "../../target/project-"));
  t.after(() => rmSync(pkg, { recursive: true, force: true }));
  const write = (name: string, body: string) => writeFileSync(join(pkg, name), body);
  write("tsconfig.json", JSON.stringify({
    compilerOptions: { strict: true, types: [], skipLibCheck: true, paths: { "@app/api": ["./api.ts"] } },
    files: ["consumer.ts"],
  }));
  write("flags.ts", "export const ready = true;\nexport const visible: boolean = true;");
  write("api.ts", 'export { ready as enabled, visible } from "./flags";');
  write("consumer.ts", 'import { enabled } from "@app/api"; export const required: true = enabled;');
  write("flags.test.ts", `
    import { test } from "node:test";
    import assert from "node:assert/strict";
    import { visible } from "./flags.ts";
    test("visible", () => assert.equal(visible, true));
  `);
  const args = ["--package", pkg, "--ordinary", "--source", "flags.ts", "--test", "flags.test.ts", "--seed", "42"];
  const report = () => JSON.parse(readFileSync(join(pkg, "gaps/results.json"), "utf8"));
  await runGaps(args);
  assert.equal(report().results[0].outcome, "survived");
  const typed = [...args, "--project", "tsconfig.json"];
  await runGaps(typed);
  const { results, excluded } = report();
  assert.equal(excluded.length, 1);
  assert.equal(excluded[0].id, "flags.ts:M1");
  assert.match(excluded[0].diagnostic, /consumer.ts.*TS2322/);
  assert.equal(results.length, 1);
  assert.equal(results[0].outcome, "killed");
  await runGaps([...typed, "--only", "flags.ts:M1"]);
  assert.deepEqual(report().results, []);
  assert.equal(report().excluded.length, 1);
  write("consumer.ts", 'import { enabled } from "@app/api"; export const required: false = enabled;');
  await assert.rejects(runGaps(typed), /consumer.ts.*TS2322/);
});
