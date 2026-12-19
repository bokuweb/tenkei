import assert from "node:assert/strict";
import { runInNewContext } from "node:vm";
import { writeFileSync } from "node:fs";
import { afterEach, test } from "vitest";
import fc from "fast-check";

const local = process.env.ENGINE !== "tanstack";
const api = process.env.ENGINE === "baseline" ? await import("../../npm/dist/baseline/npm/oracle-core.js")
  : local ? await import("../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");

function deepList() {
  let value = null;
  for (let i = 0; i < 20000; i++) value = { next: value };
  return value;
}

test("deep comparison", () => {
  assert.throws(() => api.differs("deep", "deep", deepList(), deepList()), /encoding limit/);
});

test("foreign realm", () => {
  const value = runInNewContext("[1, { a: 2 }, new Map([[1, 2]])]");
  assert.equal(api.differs("realm", "realm", value, [1, { a: 2 }, new Map([[1, 2]])]), undefined);
});

test("scalar pairs", () => {
  const values = [undefined, null, false, true, -0, 0, NaN, Infinity, -Infinity, 1, 1n, -1n, "", "1", "a=b", "在庫", "😀", "\ud800", "\udc00", "\ufffd"];
  for (const actual of values) for (const expected of values) {
    const result = api.differs("value", "scalar", actual, expected, "mismatch");
    if (Object.is(actual, expected)) assert.equal(result, undefined);
    else assert.deepEqual(result, { kind: "violation", checkpoint: "value", law: "scalar", difference: "mismatch", values: { actual, expected } });
  }
});

const inputs = fc.constant(0);
const mode = process.env.SCALAR_MODE;
api.oracleProperty({
  id: "publication",
  law: { statement: "Compare the value at publication", authority: "encoding", limits: "20,000 links" },
  histories: { arbitrary: local ? api.fastCheckCampaign(p => fc.sample(inputs, p)) : inputs, runs: 1, fixedSeeds: [] },
  model: () => ({ n: 1 }),
  driver: (_, publish) => {
    if (mode === "driver") throw new RangeError("invalid quantity");
    if (mode === "depth") return publish("deep", deepList());
    const seen = { n: 1 };
    publish("snapshot", seen);
    seen.n = 2;
  },
  check: (_, trace, expected) => api.differs("snapshot", "snapshot", trace[0].value, expected) ?? api.pass,
}, (title, body, timeout) => test(title, body, timeout));

afterEach(({ task }) => {
  if (task.name !== "publication" && task.name !== "random seed: generated") return;
  const causes = [];
  for (let error = task.result?.errors?.[0]; error; error = error.cause) {
    causes.push([error.name, error.message]);
  }
  writeFileSync(process.env.SCALAR_LOG, JSON.stringify(causes));
});
