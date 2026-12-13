import assert from "node:assert/strict";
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
