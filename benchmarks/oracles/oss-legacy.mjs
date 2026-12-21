import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { measure, prepare } from "./oss-mutations.mjs";

const { files } = JSON.parse(readFileSync(new URL("./oss-reach.json", import.meta.url)));
const saved = files.find(f => f.name === "eventemitter3");
const file = prepare(saved.path);
assert.equal(file.sha256, saved.sha256);
const pairs = file.pairs.filter(p => saved.remaining.includes(p.mutant.number));
assert.deepEqual(pairs.map(p => p.mutant.number), [33, 39]);
const history = {
  run(Emitter) {
    const emitter = new Emitter();
    emitter.on("tick", () => {});
    return emitter.eventNames();
  },
  expected: { value: ["tick"], effects: [] },
};
for (const legacyEvents of [false, true]) {
  const { result } = measure(file, { ...history, legacyEvents }, pairs);
  assert.deepEqual(result.differences, []);
  assert.deepEqual(result.unreached, legacyEvents ? [] : [33, 39]);
  assert.deepEqual(result.groups.both, legacyEvents ? [33, 39] : []);
  assert.deepEqual(result.groups.neither, result.unreached);
}
