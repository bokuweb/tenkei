import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Script } from "node:vm";
import { measure, prepare } from "./oss-mutations.mjs";
import { histories } from "./oss-reach-histories.mjs";

const { files } = JSON.parse(readFileSync(new URL("./oss-reach.json", import.meta.url)));
const checked = [];
function probe(name, targets, history, expectedKills) {
  const saved = files.find(f => f.name === name);
  const file = prepare(saved.path);
  assert.equal(file.sha256, saved.sha256);
  const pairs = file.pairs.filter(p => targets.includes(p.mutant.number));
  assert.deepEqual(pairs.map(p => p.mutant.number), targets);
  const { result } = measure(file, history, pairs);
  assert.deepEqual(result.differences, []);
  assert.deepEqual(result.unreached, []);
  assert.deepEqual(result.groups.both, expectedKills);
  checked.push(...targets.map(n => name + ":" + n));
  console.log(name, targets, result.counts);
}

probe("eventemitter3", [29, 34], {
  legacyEvents: true,
  setup: new Script("Object.prototype.inherited = 1"),
  run(Emitter) {
    const e = new Emitter();
    e.on("tick", () => {});
    return e.eventNames();
  },
  expected: { value: ["tick"], effects: [] },
}, [29, 34]);

// These two checks deliberately observe implementation details.
probe("eventemitter3", [68, 102], {
  run(Emitter, effects) {
    class Observed extends Emitter {
      removeListener(...args) {
        effects.push(args[3]);
        return super.removeListener(...args);
      }
    }
    const e = new Observed();
    let first;
    function listener() {}
    listener.apply = (_, args) => {
      first ??= args;
      effects.push(first === args);
    };
    e.once("tick", () => {});
    e.emit("tick");
    e.on("data", listener).on("data", listener);
    e.emit("data", 1, 2, 3, 4, 5, 6);
    return e.listenerCount("tick");
  },
  expected: { value: 0, effects: [true, true, true] },
}, [68, 102]);

probe("p-queue", [54, 55], {
  setup: new Script(`
    const splice = Array.prototype.splice;
    Array.prototype.splice = function (...args) {
      effects.push([this.length, ...args]);
      return Reflect.apply(splice, this, args);
    };
  `),
  run(Queue) {
    const q = new Queue();
    for (let i = 0; i < 202; i++) q.enqueue(() => i);
    for (let i = 0; i < 102; i++) q.dequeue();
    return [q.size, q.dequeue()()];
  },
  expected: { value: [100, 102], effects: [[202, 0, 102]] },
}, [54, 55]);

probe("p-queue", [31], histories["p-queue"].find(h => h.id === "remove-callback"), []);
probe("qs", [273], {
  run(stringify) {
    return [undefined, false, "key", {}, ["key"], (k, v) => v].map(filter =>
      stringify({ key: 1, other: 2 }, { filter }));
  },
  expected: { value: Array.from({ length: 6 }, (_, i) => i === 4 ? "key=1" : "key=1&other=2"), effects: [] },
}, []);

const misses = files.flatMap(f => f.unreached.filter(n =>
  !f.remaining.includes(n) && f.histories.every(h => !h.tenkei.includes(n) && !h.oracles.includes(n))
).map(n => f.name + ":" + n));
assert.deepEqual(checked.sort(), misses.sort());
