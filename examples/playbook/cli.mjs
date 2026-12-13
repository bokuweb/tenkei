import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [binary, scratch] = process.argv.slice(2);
const trace = JSON.parse(readFileSync(join(scratch, "authorizedReplayTest.json")));
const file = join(scratch, "case.json");

function run(args, status, input) {
  const result = spawnSync(binary, args, { input, encoding: "utf8" });
  assert.equal(result.status, status, JSON.stringify(result));
  if (status !== 0) {
    assert.equal(result.stdout, "");
    assert.ok(result.stderr.trim());
  }
  return status === 1 ? JSON.parse(result.stderr) : result.stdout;
}

writeFileSync(file, JSON.stringify(trace));
const { law, commands, expected } = JSON.parse(run(["decode", file], 0));
assert.equal(law, "playbook.replay_returns_original_receipt");
assert.deepEqual(commands, [
  { tag: "Start" },
  { tag: "Save", value: { operationId: "save-1", expectedRevision: 1, name: "Updated" } },
  { tag: "Save", value: { operationId: "save-2", expectedRevision: 2, name: "Later" } },
  { tag: "Save", value: { operationId: "save-1", expectedRevision: 1, name: "Updated" } },
]);
const compare = (actual, status) =>
  run(["compare"], status, JSON.stringify({ law, expected, actual }));
compare(expected, 0);
for (const [field, value] of Object.entries({
  status: 403, code: "X", responseRevision: null, revision: 5, version: 4, name: "X", auditCount: 3,
})) {
  const actual = structuredClone(expected);
  actual[3][field] = value;
  assert.deepEqual(compare(actual, 1), { law, step: 3, path: "/" + field, expected: expected[3][field], actual: value });
}
for (const actual of [expected.slice(0, 2), [...expected, expected[0]]]) {
  assert.deepEqual(compare(actual, 1), {
    law, step: Math.min(actual.length, 4), path: "",
    ...(actual.length < 4 ? { expected: expected[actual.length] } : { actual: actual[4] }),
  });
}
compare([], 2);
compare([Object.values(expected[0]), ...expected.slice(1)], 2);
run(["compare"], 2, JSON.stringify([law, expected, expected]));
run(["compare"], 2, JSON.stringify({ law: "", expected, actual: expected }));
run(["compare"], 2, "{");
run(["compare"], 2, " ".repeat(16 * 1024 * 1024) + JSON.stringify({ law, expected, actual: expected }));
for (const patch of [{ responseRevision: undefined }, { auditCount: 2 ** 53 }, { extra: 1 }]) {
  compare([{ ...expected[0], ...patch }, ...expected.slice(1)], 2);
}
for (const mutate of [
  t => t["#meta"].status = "error",
  t => t.states.splice(1),
  t => t.states[1].command = t.states[0].command,
  t => t.states[0].command = t.states[1].command,
  t => t.states[1].law = "other",
  t => t.states.forEach(s => delete s.law),
  t => t.states[0].observation.status = ["0"],
  t => t.states[1].command.value = ["save-1", { "#bigint": "1" }, "Updated"],
  t => t.states[0].observation.extra = 1,
  t => t.states[0].observation.status["#bigint"] = "65536",
  t => t.states[1].command.value.extra = true,
  t => t.states[1].command.value.expectedRevision["#bigint"] = "01",
  t => t.states[1].observation.response.value["#bigint"] = "9007199254740992",
  t => t.states[0].command.value["#tup"].push(null),
]) {
  const copy = structuredClone(trace);
  mutate(copy);
  writeFileSync(file, JSON.stringify(copy));
  run(["decode", file], 2);
  run(["replay", file], 2);
}
trace.states[0].observation.name = "Wrong";
trace.states[1].observation.code = "Wrong";
writeFileSync(file, JSON.stringify(trace));
assert.deepEqual(run(["replay", file], 1), {
  law, step: 0, path: "/name", expected: "Wrong", actual: "Initial",
});
console.log("CLI input, first mismatch and all observation fields verified.");

function driver(source, status) {
  const result = spawnSync(process.execPath, [
    "examples/playbook/replay.ts", file, binary, "--driver", process.execPath, "-e", source,
  ], { encoding: "utf8" });
  assert.equal(result.status, status, JSON.stringify(result));
  assert.equal(result.stdout, "");
  assert.ok(result.stderr.trim());
  return result.stderr;
}
driver("process.exit(1)", 2);
driver("console.log('invalid json')", 2);
driver("console.log('[{}]')", 2);
driver("console.log('[]')", 2);
const difference = driver(`
  const commands = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
  require("node:assert/strict").deepEqual(commands, ${JSON.stringify(commands)});
  console.log(JSON.stringify([{status:0, code:"", responseRevision:null,
    revision:1, version:1, name:"Initial", auditCount:0}]));
`, 1);
assert.deepEqual(JSON.parse(difference), {
  law, step: 0, path: "/name", expected: "Wrong", actual: "Initial",
});
console.log("External driver input, mismatch and error handling verified.");
