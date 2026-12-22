import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { chromium } from "./oss-focus-deps/node_modules/playwright-core/index.mjs";

const file = "react_components/PaginationBoxView.js";
const json = path => JSON.parse(readFileSync(new URL(path, import.meta.url)));
const inputs = [
  { id: "optional", props: { pageCount: 3 }, keys: ["Tab", "Enter", "Enter", "Tab"] },
  { id: "null", props: { pageCount: 3, onPageChange: null, onPageActive: null }, keys: ["Tab", "Enter", "Enter"] },
  { id: "stay", props: { pageCount: 3 }, keys: ["Tab", "Enter"] },
  { id: "first", props: { pageCount: 6, pageRangeDisplayed: 1, marginPagesDisplayed: 0 }, keys: ["Tab", "Enter"] },
  { id: "forward", props: { pageCount: 11, initialPage: 7, pageRangeDisplayed: 4, marginPagesDisplayed: 0 },
    keys: ["Shift+Tab", "Shift+Tab", "Enter"] },
  { id: "back", props: { pageCount: 12, initialPage: 6, pageRangeDisplayed: 6, marginPagesDisplayed: 1 },
    keys: ["Tab", "Tab", "Tab", "Enter"] },
  { id: "aria", props: { pageCount: 3, initialPage: 2, extraAriaContext: "pages" }, keys: ["Tab", "Enter"] },
  { id: "invalid", props: { pageCount: 3, initialPage: 3 }, keys: [] },
  { id: "fraction", props: { pageCount: 3.5, forcePage: 4 }, keys: [] },
  { id: "controlled", props: { pageCount: 3, forcePage: 2 },
    updates: [{ forcePage: 1 }, { forcePage: 2 }, { forcePage: 3 }, { pageCount: 3.5 }], keys: [] },
];

function install(file) {
  const root = document.getElementById("root");
  window.hits = new Set();
  window.start = ({ engine, number }) => {
    window.__oracleGaps = window.mutationSwitch({
      active: number, hit(id) { if (number === null) window.hits.add(id); }, infect() {}, outcome() {},
    });
    const modules = { react: window.React, "prop-types": window.PropTypes };
    function load(id) {
      if (!modules[id]) {
        const path = "react_components/" + id.slice(2) + ".js";
        const build = path === file && engine !== "source"
          ? window.variants[engine === "oracles" ? "oracles" : number]
          : window.sources[path];
        modules[id] = {};
        build(modules[id], load);
      }
      return modules[id];
    }
    const Component = engine === "npm" ? window.ReactPaginate.default : load("./index").default;
    const traces = {};
    let trace;
    console.warn = message => trace.warnings.push(message);
    window.onerror = (_message, _source, _line, _column, error) => {
      trace.errors.push(error.name);
      return true;
    };
    window.snapshot = () => {
      const focused = document.activeElement;
      trace.steps.push({
        focus: focused.getAttribute("aria-label") || focused.id || focused.tagName,
        current: root.querySelector("[aria-current=page]")?.textContent ?? null,
        labels: Array.from(root.querySelectorAll("a"), a => a.getAttribute("aria-label")),
      });
    };
    window.mount = ({ id, props, keys, updates = [] }) => {
      trace = traces[id] = { steps: [], events: [], warnings: [], errors: [] };
      const options = { ...props };
      if (id !== "optional") {
        options.onClick = info => {
          trace.events.push([info.event.type, info.selected, info.nextSelectedPage ?? null]);
          if (id === "stay") return info.selected;
        };
      }
      if (id !== "optional" && id !== "null") {
        options.onPageChange = ({ selected }) => trace.events.push(["change", selected]);
      }
      if (id === "aria") options.ariaLabelBuilder = n => String(n);
      document.getElementById(keys[0] === "Shift+Tab" ? "after" : "before").focus();
      for (const update of [{}, ...updates]) {
        Object.assign(options, update);
        ReactDOM.render(React.createElement(Component, options), root);
        window.snapshot();
      }
    };
    window.finish = () => ReactDOM.unmountComponentAtNode(root);
    window.traces = traces;
  };
}

async function observe(page, engine, number = null, timing) {
  await page.evaluate(params => window.start(params), { engine, number });
  for (const input of inputs) {
    await page.evaluate(input => window.mount(input), input);
    for (const key of input.keys) {
      const start = performance.now();
      await page.keyboard.press(key);
      if (timing) timing.keyMs += performance.now() - start;
      await page.evaluate(() => window.snapshot());
    }
    await page.evaluate(() => window.finish());
  }
  return page.evaluate(() => window.traces);
}

function sweep({ engine, number, survivors }) {
  window.start({ engine, number });
  const stats = Object.fromEntries(survivors.map(n => [n, { hits: 0 }]));
  if (engine === "oracles" && number === null) {
    window.__oracleGaps = window.mutationSwitch({
      active: null, hit(id) { if (stats[id]) stats[id].hits++; }, infect() {}, outcome() {},
      operand(id, a, b) {
        if (!stats[id]) return;
        const key = a === b ? "equal" : a < b ? "less" : "greater";
        stats[id][key] = (stats[id][key] ?? 0) + 1;
      },
    });
  }
  const rows = [];
  let clicks = 0;
  for (let pageCount = 1; pageCount <= 8; pageCount++) {
    for (let initialPage = 0; initialPage < pageCount; initialPage++) {
      for (let pageRangeDisplayed = 0; pageRangeDisplayed <= 6; pageRangeDisplayed++) {
        for (let marginPagesDisplayed = 0; marginPagesDisplayed <= 2; marginPagesDisplayed++) {
          const props = { pageCount, initialPage, pageRangeDisplayed, marginPagesDisplayed };
          const traces = [];
          // Remount before each jump so the two directions start on the same page.
          for (let i = 0; ; i++) {
            window.mount({ id: "aria", props, keys: [] });
            const jumps = document.querySelectorAll('#root a[aria-label^="Jump "]');
            if (jumps[i]) {
              jumps[i].click();
              window.snapshot();
              clicks++;
            }
            traces.push(window.traces.aria);
            window.finish();
            if (i + 1 >= jumps.length) break;
          }
          rows.push(JSON.stringify(traces));
        }
      }
    }
  }
  return { rows, clicks, stats };
}

async function followUp(page, survivors) {
  const run = (engine, number = null) => page.evaluate(sweep, { engine, number, survivors });
  const expected = await run("npm");
  assert.equal(expected.rows.length, 756);
  assert.ok(expected.clicks > 0);
  for (const row of expected.rows) {
    for (const trace of JSON.parse(row)) assert.deepEqual(trace.errors, []);
  }
  const control = await run("oracles");
  assert.deepEqual(control.rows, expected.rows);
  assert.deepEqual((await run("source")).rows, expected.rows);
  const differences = {};
  for (const engine of ["oracles", "tenkei"]) {
    differences[engine] = {};
    for (const n of survivors) {
      const { rows } = await run(engine, n);
      differences[engine][n] = rows.flatMap((row, i) => row === expected.rows[i] ? [] : [i]);
    }
  }
  return { cases: expected.rows.length, clicks: expected.clicks, control: control.stats, differences };
}

function divergence(expected, actual) {
  const changed = [];
  let first;
  for (const [id, trace] of Object.entries(expected)) {
    for (const [field, before] of Object.entries(trace)) {
      const after = actual[id][field];
      if (isDeepStrictEqual(before, after)) continue;
      changed.push(id + "." + field);
      if (first) continue;
      const index = before.findIndex((value, i) => !isDeepStrictEqual(value, after[i]));
      const i = index === -1 ? before.length : index;
      first = { index: i, expected: before[i] ?? null, actual: after[i] ?? null };
    }
  }
  return first ? { changed, first } : { changed };
}

export async function measureFocus({ pages, prepare, transpile, read, verify, mutationSwitch }) {
  const prior = json("./oss-interactions.json").subjects.find(s => s.name === "react-paginate");
  const { sha256, groups: old, unreached } = prior.files.find(f => f.file === file);
  const edge = json("./oss-edge.json").subjects.find(s => s.name === prior.name);
  assert.deepEqual(edge.files.find(f => f.file === file).groups.both, unreached);
  const numbers = old.neither.filter(n => !unreached.includes(n));
  assert.equal(numbers.length, 42);
  const version = JSON.parse(read("react-paginate/package.json")).version;
  assert.equal(prior.version, version);
  const { mutants, switchedText, changes } = prepare(file, pages[file], { sha256, numbers });
  const sources = Object.entries(pages).map(([name, text]) => JSON.stringify(name) + ":" + transpile(name, text));
  const variants = changes.map((text, i) => numbers[i] + ":" + transpile(file, text));
  variants.push("oracles:" + transpile(file, switchedText));

  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ offline: true });
    await page.setContent('<button id="before"></button><div id="root"></div><button id="after"></button>');
    for (const path of ["react/umd/react.production.min.js", "react-dom/umd/react-dom.production.min.js",
      "prop-types/prop-types.min.js", "react-paginate/dist/react-paginate.js"]) {
      await page.addScriptTag({ content: read(path) });
    }
    await page.addScriptTag({ content: `window.mutationSwitch = ${mutationSwitch};
      window.sources = {${sources.join(",")}}; window.variants = {${variants.join(",")}};` });
    await page.evaluate(install, file);
    const expected = await observe(page, "npm");
    assert.deepEqual(Object.values(expected).flatMap(t => t.errors), []);
    assert.equal(expected.optional.steps[1].focus, "Page 2");
    assert.equal(expected.optional.steps[2].current, "2");
    assert.equal(expected.optional.steps[4].focus, "Page 3");
    assert.equal(expected.forward.steps.at(-1).current, "11");
    assert.equal(expected.back.steps.at(-1).current, "1");
    assert.deepEqual(await observe(page, "source"), expected);
    assert.deepEqual(await observe(page, "oracles"), expected);
    const hits = await page.evaluate(() => [...window.hits]);
    const runs = { oracles: [], tenkei: [] };
    const keysMs = { oracles: [], tenkei: [] };
    const samples = {};
    const engines = ["oracles", "tenkei"];
    for (let i = 0; i < (verify ? 1 : 5); i++) {
      for (const engine of engines) {
        const values = [];
        const timing = { keyMs: 0 };
        const start = performance.now();
        for (const number of numbers) values.push(await observe(page, engine, number, timing));
        runs[engine].push(+(performance.now() - start).toFixed(2));
        keysMs[engine].push(+timing.keyMs.toFixed(2));
        samples[engine] ??= values;
        assert.deepEqual(values, samples[engine]);
      }
      engines.reverse();
    }
    const groups = { both: [], oraclesOnly: [], tenkeiOnly: [], neither: [] };
    const evidence = mutants.map(({ number, key }, i) => {
      const a = samples.oracles[i], b = samples.tenkei[i];
      const outA = !isDeepStrictEqual(a, expected), outB = !isDeepStrictEqual(b, expected);
      groups[outA ? (outB ? "both" : "oraclesOnly") : (outB ? "tenkeiOnly" : "neither")].push(number);
      const oracles = divergence(expected, a);
      return isDeepStrictEqual(a, b)
        ? { number, key, shared: oracles }
        : { number, key, oracles, tenkei: divergence(expected, b) };
    });
    const differences = evidence.filter(e => !e.shared).map(e => e.number);
    const followup = await followUp(page, groups.neither);
    const result = { file, sha256, tested: numbers.length, groups, differences,
      unreached: numbers.filter(n => !hits.includes(n)), evidence, followup };
    return {
      chromium: browser.version(), playwright: json("./oss-focus-deps/node_modules/playwright-core/package.json").version,
      subjects: [{ name: prior.name, version, inputs, expected, files: [result] }],
      timing: { node: process.version, platform: process.platform, arch: process.arch, runsMs: { [file]: runs }, keysMs },
    };
  } finally {
    await browser.close();
  }
}
