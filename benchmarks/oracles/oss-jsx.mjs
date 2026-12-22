import { interactions } from "./oss-interactions.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { isDeepStrictEqual } from "node:util";
import { Script, createContext } from "node:vm";
import ts from "typescript";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { catalog, compareFile, reference } from "./generated-keys.mjs";
import mutationSwitch from "./node_modules/@tanstack/oracles/oracle-gaps/mutation-switch.cjs";
import { instrument } from "./node_modules/@tanstack/oracles/oracle-gaps/schemata.mjs";

const focus = process.argv.includes("--focus");
const edge = process.argv.includes("--edge");
const interactive = edge || process.argv.includes("--interactions");
const baseline = interactive && JSON.parse(readFileSync(new URL(edge ? "./oss-interactions.json" : "./oss-jsx.json", import.meta.url)));
const verify = process.argv.includes("--check");
process.env.NODE_ENV = "production";
const require = createRequire(new URL("./oss-jsx-deps/package.json", import.meta.url));
const React = require("react");
const h = React.createElement;
const { renderToStaticMarkup: render } = require("react-dom/server");
const { getCoreRowModel } = require("@tanstack/table-core");
const read = path => readFileSync(new URL("./oss-jsx-deps/node_modules/" + path, import.meta.url), "utf8");
const sha256 = text => createHash("sha256").update(text).digest("hex");
const wasm = await loadTenkei();
const timeout = 1000;

const map = JSON.parse(read("react-paginate/dist/react-paginate.js.map"));
const pages = {};
for (const [i, name] of map.sources.entries()) {
  const file = name.match(/react_components\/\w+\.js$/)?.[0];
  if (file) pages[file] = map.sourcesContent[i];
}

const subjects = [
  {
    name: "react-paginate", entry: "react_components/index.js", sources: pages,
    inputs: [
      { pageCount: 0, renderOnZeroPageCount: null },
      { pageCount: 1 },
      { pageCount: 2, initialPage: 1, pageRangeDisplayed: 1, marginPagesDisplayed: 0 },
      {
        pageCount: 11, initialPage: 5, pageRangeDisplayed: 3, marginPagesDisplayed: 1,
        pageClassName: "item", pageLinkClassName: "link", activeLinkClassName: "current",
        hrefBuilder: page => "/page/" + page, pageLabelBuilder: page => "#" + page,
      },
    ],
    draw(api, props) {
      return render(h(api.default, props));
    },
  },
  {
    name: "@tanstack/react-table", entry: "src/index.tsx",
    sources: { "src/index.tsx": read("@tanstack/react-table/src/index.tsx") },
    inputs: ["text", "function", "memo", "null"],
    draw(api, input) {
      function Table() {
        const table = api.useReactTable({
          data: [{ title: "A&B" }], columns: [{ accessorKey: "title" }], getCoreRowModel: getCoreRowModel(),
        });
        const cell = table.getRowModel().rows[0].getVisibleCells()[0];
        const label = ctx => h("strong", null, ctx.getValue());
        const component = { text: "plain", function: label, memo: React.memo(label), null: null }[input];
        return h("td", null, api.flexRender(component, cell.getContext()));
      }
      return render(h(Table));
    },
  },
];

function transpile(fileName, text) {
  const { outputText, diagnostics } = ts.transpileModule(text, {
    fileName, reportDiagnostics: true,
    compilerOptions: {
      module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.React, target: ts.ScriptTarget.ES2022,
      esModuleInterop: true, allowJs: true,
    },
  });
  assert.deepEqual(diagnostics.map(d => d.messageText), [], fileName);
  return "(function(exports, require){\n" + outputText + "\n})";
}

function compile(fileName, text) {
  return new Script(transpile(fileName, text), { filename: fileName });
}

const run = new Script("draw(load(entry))");
function observe(subject, scripts, hooks) {
  const cache = new Map();
  function load(path) {
    if (!cache.has(path)) {
      const exports = {};
      scripts[path].runInContext(context)(exports, id =>
        id.startsWith("./") ? load("react_components/" + id.slice(2) + ".js") : require(id));
      cache.set(path, exports);
    }
    return cache.get(path);
  }
  const context = createContext({
    ...(edge ? { console: { warn: msg => console.warn(msg) } } : {}),
    __oracleGaps: hooks, entry: subject.entry, load,
    draw: api => subject.inputs.map(input => {
      try {
        return subject.draw(api, input);
      } catch (error) {
        return { error: error.name };
      }
    }),
  });
  return run.runInContext(context, { timeout });
}

function prepare(file, text, subset) {
  const { sites, unexpected, tenkei } = compareFile(wasm, file, text);
  assert.deepEqual(unexpected, []);
  assert.deepEqual(sites.filter(s => !s.matched || s.invalid), []);
  let mutants = reference(file, text);
  if (subset) {
    assert.equal(sha256(text), subset.sha256);
    mutants = mutants.filter(m => subset.numbers.includes(m.number));
    assert.deepEqual(mutants.map(m => m.number), subset.numbers);
  }
  const edits = new Map(catalog(wasm, file, text).map(e => [e.key, e]));
  const switchedText = instrument(ts, file, text, file).code;
  const bytes = Buffer.from(text);
  const changes = mutants.map(({ key }) => {
    const { start, end, replacement } = edits.get(key);
    return bytes.subarray(0, start).toString() + replacement + bytes.subarray(end).toString();
  });
  return { sites, tenkei, mutants, switchedText, changes };
}

function measure(subject, originals, expected, file, text, subset) {
  const { sites, tenkei, mutants, switchedText, changes } = prepare(file, text, subset);
  const switched = { ...originals, [file]: compile(file, switchedText) };
  const reached = new Set();
  const hooks = active => mutationSwitch({
    active, hit(id) { if (active === null) reached.add(id); }, infect() {}, outcome() {},
  });
  assert.deepEqual(observe(subject, switched, hooks(null)), expected);
  const scripts = changes.map(code => ({ ...originals, [file]: compile(file, code) }));

  const runs = { oracles: [], tenkei: [] };
  const samples = {};
  const engines = ["oracles", "tenkei"];
  for (let i = 0; i < (verify ? 1 : 5); i++) {
    for (const engine of engines) {
      const start = performance.now();
      const values = mutants.map(({ number }, index) => engine === "oracles"
        ? observe(subject, switched, hooks(number))
        : observe(subject, scripts[index]));
      runs[engine].push(+(performance.now() - start).toFixed(2));
      samples[engine] ??= values;
      assert.deepEqual(values, samples[engine]);
    }
    engines.reverse();
  }
  const groups = { both: [], oraclesOnly: [], tenkeiOnly: [], neither: [] };
  const differences = [];
  const unreached = [];
  const exceptions = { oracles: [], tenkei: [] };
  for (const [i, { number, key }] of mutants.entries()) {
    const a = samples.oracles[i];
    const b = samples.tenkei[i];
    const outA = !isDeepStrictEqual(a, expected);
    const outB = !isDeepStrictEqual(b, expected);
    groups[outA ? (outB ? "both" : "oraclesOnly") : (outB ? "tenkeiOnly" : "neither")].push(number);
    if (!isDeepStrictEqual(a, b)) differences.push({ number, key, oracles: a, tenkei: b });
    if (!reached.has(number)) unreached.push(number);
    for (const engine of engines) {
      if (samples[engine][i].some(o => o.error)) exceptions[engine].push(number);
    }
  }
  const result = {
    file, sha256: sha256(text), matched: sites.length, tenkei,
    counts: Object.fromEntries(Object.entries(groups).map(([key, ids]) => [key, ids.length])),
    groups, unreached, exceptions, differences,
  };
  if (file === "react_components/PageView.js") {
    const followup = {
      entry: file, inputs: [2],
      draw(api, page) {
        let clicks = 0;
        const item = api.default({
          selected: false, page, pageLabelBuilder: n => n,
          pageSelectedHandler: () => clicks++, getEventListener: onClick => ({ onClick }),
        });
        item.props.children.props.onClick?.();
        return clicks;
      },
    };
    const index = mutants.findIndex(m => m.original === "getEventListener(pageSelectedHandler)");
    const { key, number } = mutants[index];
    assert.ok(groups.neither.includes(number));
    assert.deepEqual(observe(followup, originals), [1]);
    assert.deepEqual(observe(followup, switched, hooks(null)), [1]);
    const oracles = observe(followup, switched, hooks(number));
    const tenkei = observe(followup, scripts[index]);
    assert.deepEqual(oracles, [0]);
    assert.deepEqual(tenkei, [0]);
    result.followup = { key, number, expected: [1], oracles, tenkei };
  }
  return { result, runs };
}

if (process.argv.includes("--stale")) {
  const { checkSavedHandler } = await import("./oss-stale.mjs");
  checkSavedHandler({ prepare, pages, compile, observe, mutationSwitch });
  process.exit(0);
}

const report = {
  ...(interactive ? { renderer: require("react-test-renderer/package.json").version } : {}),
  oracles: JSON.parse(readFileSync(new URL("./node_modules/@tanstack/oracles/package.json", import.meta.url))).version,
  react: React.version, typescript: ts.version, ...(focus ? {} : { timeout }), subjects: [],
  timing: { node: process.version, platform: process.platform, arch: process.arch, runsMs: {} },
};
if (focus) {
  assert.ok(!interactive);
  const { measureFocus } = await import("./oss-focus.mjs");
  Object.assign(report, await measureFocus({ pages, prepare, transpile, read, verify, mutationSwitch }));
}
for (const subject of focus ? [] : subjects) {
  if (interactive) Object.assign(subject, interactions(subject.name, edge));
  const { name, inputs, sources, draw } = subject;
  const previous = interactive && baseline.subjects.find(s => s.name === name);
  const version = JSON.parse(read(name + "/package.json")).version;
  if (interactive) assert.equal(previous.version, version);
  const expected = inputs.map(input => draw(require(name), input));
  const originals = Object.fromEntries(Object.entries(sources).map(([file, text]) => [file, compile(file, text)]));
  assert.deepEqual(observe(subject, originals), expected);
  const files = [];
  for (const [file, text] of Object.entries(sources)) {
    const prior = interactive && previous.files.find(f => f.file === file);
    if (interactive && !prior?.unreached.length) continue;
    const subset = prior && { sha256: prior.sha256, numbers: prior.unreached };
    const { result, runs } = measure(subject, originals, expected, file, text, subset);
    if (interactive) result.tested = subset.numbers.length;
    files.push(result);
    report.timing.runsMs[file] = runs;
  }
  report.subjects.push({ name, ...(interactive ? { inputs } : {}), version, expected, files });
}
if (interactive) {
  assert.equal(report.subjects.flatMap(s => s.files).reduce((n, f) => n + f.tested, 0), edge ? 14 : 148);
}
if (verify) {
  const path = focus ? "./oss-focus.json" : edge ? "./oss-edge.json" : interactive ? "./oss-interactions.json" : "./oss-jsx.json";
  const saved = JSON.parse(readFileSync(new URL(path, import.meta.url)));
  assert.deepEqual({ ...report, timing: null }, { ...saved, timing: null });
  console.log("Verified JSX and TSX mutations");
} else {
  console.log(JSON.stringify(report, null, 2).replace(/\[[\s\d,]+\]/g, list => list.replace(/\s+/g, "")));
}
