import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { isDeepStrictEqual } from "node:util";
import { Script, createContext } from "node:vm";
import ts from "typescript";
import { loadTenkei, mutationEffectDifference } from "../../npm/dist/npm/node.js";
import { catalog, compareFile, reference } from "./generated-keys.mjs";
import mutationSwitch from "./node_modules/@tanstack/oracles/oracle-gaps/mutation-switch.cjs";
import { instrument } from "./node_modules/@tanstack/oracles/oracle-gaps/schemata.mjs";
import lowerBound from "./node_modules/queuefixed/dist/lower-bound.js";

const subjects = [
  {
    path: "yocto-queue/index.js",
    run(Queue) {
      const q = new Queue();
      q.enqueue("a");
      q.enqueue("b");
      const before = [q.size, q.peek(), ...q];
      const removed = [q.dequeue()];
      q.enqueue("c");
      const drain = q.drain();
      for (let i = 0; i < 3; i++) {
        const next = drain.next();
        if (next.done) break;
        removed.push(next.value);
      }
      return [before, removed, q.size, q.peek(), q.dequeue()];
    },
    expected: { value: [[2, "a", "a", "b"], ["a", "b", "c"], 0, undefined, undefined], effects: [] },
  },
  {
    path: "queuefixed/dist/priority-queue.js",
    run(Queue, effects) {
      const q = new Queue();
      function add(id, priority) {
        q.enqueue(() => effects.push(id), { id, priority });
      }
      add("a", 1);
      add("b", 1);
      add("c", 2);
      q.dequeue()();
      q.setPriority("b", 3);
      q.remove("c");
      const before = [q.size, q.filter({ priority: 1 }).length];
      q.dequeue()();
      q.dequeue()();
      return [before, q.size, q.dequeue()];
    },
    expected: { value: [[2, 1], 0, undefined], effects: ["c", "b", "a"] },
  },
  {
    path: "eventemitter3/index.js",
    followup: {
      number: 67,
      run(Emitter, effects) {
        const emitter = new Emitter();
        emitter.once("tick", x => effects.push(x));
        return [emitter.emit("tick", 1), emitter.emit("tick", 2)];
      },
      expected: { value: [true, false], effects: [1] },
    },
    run(Emitter, effects) {
      const emitter = new Emitter();
      const record = x => effects.push("on:" + x);
      emitter.once("tick", x => effects.push("once:" + x));
      emitter.on("tick", record);
      const first = emitter.emit("tick", 1);
      const count = emitter.listenerCount("tick");
      const second = emitter.emit("tick", 2);
      emitter.off("tick", record);
      return [first, count, second, emitter.emit("tick", 3), emitter.eventNames()];
    },
    expected: { value: [true, 1, true, false, []], effects: ["once:1", "on:1", "on:2"] },
  },
  {
    path: "qsfixed/lib/stringify.js",
    run(stringify, effects) {
      return stringify({ a: [1, 2], nested: { text: "a b" }, skip: null }, {
        skipNulls: true,
        filter(key, value) {
          effects.push(key);
          return value;
        },
      });
    },
    expected: {
      value: "a%5B0%5D=1&a%5B1%5D=2&nested%5Btext%5D=a%20b",
      effects: ["", "a", "a[0]", "a[1]", "nested", "nested[text]"],
    },
  },
];

const read = path => readFileSync(new URL("./node_modules/" + path, import.meta.url), "utf8");
const metadata = name => JSON.parse(read(name + "/package.json"));
const timeout = 500;
const wasm = await loadTenkei();

function compile(text, path) {
  // The two ESM files export a single class. Bind the original lower-bound helper.
  const body = text.replace("import lowerBound from './lower-bound.js';", "")
    .replace("export default class ", "module.exports = class ");
  return new Script(`"use strict";\n${body}\n;drive(module.exports, effects, Date)`, { filename: path });
}

function observe(script, subject, hooks) {
  const effects = [];
  const context = {
    module: { exports: {} }, require: subject.require, lowerBound,
    drive: subject.run, effects, __oracleGaps: hooks,
  };
  let value;
  try {
    if (subject.legacyEvents || subject.setup) {
      createContext(context);
      if (subject.legacyEvents) new Script("delete Object.create; delete Object.getOwnPropertySymbols").runInContext(context);
      subject.setup?.runInContext(context, { timeout });
      value = script.runInContext(context, { timeout });
    } else {
      value = script.runInNewContext(context, { timeout });
    }
  } catch (error) {
    if (error.code === "ERR_SCRIPT_EXECUTION_TIMEOUT") throw error;
    return { error: error.name, effects };
  }
  return structuredClone({ value, effects });
}

export function prepare(path) {
  const require = createRequire(new URL("./node_modules/" + path, import.meta.url));
  const source = "src/" + path;
  const { name, version } = metadata(path.split("/")[0]);
  const text = read(path);
  const bytes = Buffer.from(text);
  const { sites, unexpected } = compareFile(wasm, source, text);
  const upstream = reference(source, text);
  const edits = new Map(catalog(wasm, source, text).map(edit => [edit.key, edit]));
  const { code } = instrument(ts, source, text, source);
  const switched = compile(code, path);
  const original = compile(text, path);
  const pairs = [];
  const unpaired = [];
  for (const [index, mutant] of upstream.entries()) {
    const { key, matched, invalid } = sites[index];
    assert.equal(key, mutant.key);
    if (!matched || invalid) {
      unpaired.push(sites[index]);
      continue;
    }
    const { start, end, replacement } = edits.get(key);
    const changed = bytes.subarray(0, start).toString() + replacement + bytes.subarray(end).toString();
    pairs.push({ mutant, changed });
  }

  const sha256 = createHash("sha256").update(bytes).digest("hex");
  return { name, version, path, sha256, require, switched, original, pairs, upstream, unpaired, unexpected };
}

// Intern both traces together, so undefined, null and non-finite numbers
// retain the same distinctions used by the original observation check.
function effectLabel(expected, actual) {
  const events = [];
  function token(event) {
    const i = events.findIndex(e => isDeepStrictEqual(e, event));
    return String(i < 0 ? events.push(event) - 1 : i);
  }
  const diff = mutationEffectDifference(wasm, expected.map(token), actual.map(token));
  assert.ok(diff);
  return `effects@${diff.first}(-${diff.missing},+${diff.extra})`;
}

export function measure(file, history, pairs = file.pairs, { traceEffects = false } = {}) {
  const { path, switched, original } = file;
  const subject = { ...history, require: file.require };
  const { expected } = subject;
  const reached = new Set();
  const hooks = active => mutationSwitch({
    active, hit(id) { if (active === null) reached.add(id); }, infect() {}, outcome() {},
  });
  assert.deepEqual(observe(original, subject), expected, path);
  assert.deepEqual(observe(switched, subject, hooks(null)), expected, path);

  function execute(engine) {
    const start = performance.now();
    const outcomes = pairs.map(({ mutant, changed }) => engine === "oracles"
      ? observe(switched, subject, hooks(mutant.number))
      : observe(compile(changed, path), subject));
    return { ms: +(performance.now() - start).toFixed(2), outcomes };
  }
  const runs = { oracles: [], tenkei: [] };
  const sample = {};
  for (let i = 0; i < 5; i++) {
    for (const engine of i % 2 ? ["tenkei", "oracles"] : ["oracles", "tenkei"]) {
      const { ms, outcomes } = execute(engine);
      runs[engine].push(ms);
      sample[engine] ??= outcomes;
      assert.deepEqual(outcomes, sample[engine], path + " " + engine);
    }
  }

  const groups = { both: [], oraclesOnly: [], tenkeiOnly: [], neither: [] };
  const differences = [];
  const effectsOnly = [];
  const unreached = [];
  for (const [i, { mutant: { number, key } }] of pairs.entries()) {
    const oracles = sample.oracles[i];
    const tenkei = sample.tenkei[i];
    const a = !isDeepStrictEqual(oracles, expected);
    const b = !isDeepStrictEqual(tenkei, expected);
    const group = a === b ? (a ? "both" : "neither") : (a ? "oraclesOnly" : "tenkeiOnly");
    groups[group].push(number);
    if (!reached.has(number)) unreached.push(number);
    if (!isDeepStrictEqual(oracles, tenkei)) differences.push({ number, key, oracles, tenkei });
    if (a && b && !oracles.error && !tenkei.error &&
        isDeepStrictEqual(oracles.value, expected.value) && isDeepStrictEqual(tenkei.value, expected.value)) {
      effectsOnly.push(number);
    }
  }
  const { name, version, sha256, upstream, unpaired, unexpected } = file;
  const result = {
    name, version, path, sha256,
    upstream: upstream.length, paired: pairs.length, unpaired, unexpected, unreached, effectsOnly,
    counts: Object.fromEntries(Object.entries(groups).map(([key, ids]) => [key, ids.length])),
    exceptions: {
      oracles: sample.oracles.filter(o => o.error).length,
      tenkei: sample.tenkei.filter(o => o.error).length,
    },
    groups, differences,
  };
  if (subject.followup) {
    // This second history was selected after the first run. Keep it outside the score.
    const { number, run, expected } = subject.followup;
    const replay = { ...subject, run };
    const { mutant, changed } = pairs.find(p => p.mutant.number === number);
    assert.ok(groups.neither.includes(number));
    assert.deepEqual(observe(original, replay), expected);
    assert.deepEqual(observe(switched, replay, hooks(null)), expected);
    const oracles = observe(switched, replay, hooks(number));
    const tenkei = observe(compile(changed, path), replay);
    assert.deepEqual(oracles, { value: [true, true], effects: [1, 2] });
    assert.deepEqual(tenkei, oracles);
    result.followup = { number, key: mutant.key, expected, oracles, tenkei };
  }
  const observations = {};
  for (const [i, { mutant: { number } }] of pairs.entries()) {
    if (!reached.has(number)) continue;
    observations[number] = {};
    for (const engine of ["oracles", "tenkei"]) {
      const actual = sample[engine][i];
      const changes = [];
      if (actual.error !== expected.error) changes.push(actual.error ? "throws:" + actual.error : "returned");
      if (!isDeepStrictEqual(actual.value, expected.value)) changes.push("value");
      if (!isDeepStrictEqual(actual.effects, expected.effects)) {
        changes.push(traceEffects ? effectLabel(expected.effects, actual.effects) : "effects");
      }
      observations[number][engine] = changes.join("+") || "unchanged";
    }
  }
  return { result, runs, observations };
}

export function newReport() {
  return {
    oracles: metadata("@tanstack/oracles").version, typescript: ts.version,
    timeoutMs: timeout, files: [], timing: { node: process.version, platform: process.platform, arch: process.arch, runsMs: {} },
  };
}

if (import.meta.main) {
  const report = newReport();
  for (const subject of subjects) {
    const { result, runs } = measure(prepare(subject.path), subject);
    report.files.push(result);
    report.timing.runsMs[subject.path] = runs;
  }
  if (process.argv.includes("--check")) {
    const saved = JSON.parse(readFileSync(new URL("./oss-mutations.json", import.meta.url), "utf8"));
    assert.deepEqual({ ...report, timing: null }, { ...saved, timing: null });
    console.log("Verified", report.files.reduce((n, f) => n + f.paired, 0), "paired mutations");
  } else {
    // Keep mutant ID lists on one line.
    console.log(JSON.stringify(report, null, 2).replace(/\[[\s\d,]+\]/g, list => list.replace(/\s+/g, "")));
  }
}
