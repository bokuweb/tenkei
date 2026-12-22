import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";

const require = createRequire(new URL("./oss-jsx-deps/package.json", import.meta.url));

export function checkSavedHandler({ prepare, pages, compile, observe, mutationSwitch }) {
  const { createElement: h } = require("react");
  const { create } = require("react-test-renderer");
  const file = "react_components/PaginationBoxView.js";
  const prior = JSON.parse(readFileSync(new URL("./oss-focus.json", import.meta.url)));
  const saved = prior.subjects[0].files.find(f => f.file === file);
  const numbers = saved.groups.neither;
  assert.deepEqual(numbers, [164, 194, 217, 342, 343]);
  const { mutants, changes, switchedText } = prepare(file, pages[file], { sha256: saved.sha256, numbers });
  const subject = {
    entry: "react_components/index.js",
    inputs: [5, 7],
    draw(api, selected) {
      const events = [];
      const props = {
        pageCount: 11, forcePage: 5, pageRangeDisplayed: 3, marginPagesDisplayed: 1,
        onClick({ index, selected, nextSelectedPage }) {
          events.push(["click", index, selected, nextSelectedPage]);
        },
        onPageChange({ selected }) { events.push(["change", selected]); },
      };
      const view = create(h(api.default, props));
      try {
        const links = () => view.root.findAllByType("a");
        const savedClick = links().find(a => a.props["aria-label"] === "Jump forward").props.onClick;
        view.update(h(api.default, { ...props, forcePage: selected }));
        savedClick({ preventDefault() {} });
        events.push(["page", links().find(a => a.props["aria-current"] === "page").children.join("")]);
        return events;
      } finally {
        view.unmount();
      }
    },
  };
  const trace = (from, to) => [["click", 7, from, to], ["change", to], ["page", String(to + 1)]];
  const expected = [trace(5, 8), trace(7, 4)];
  assert.deepEqual(subject.inputs.map(i => subject.draw(require("react-paginate"), i)), expected);
  const originals = Object.fromEntries(Object.entries(pages).map(([name, text]) => [name, compile(name, text)]));
  const switched = { ...originals, [file]: compile(file, switchedText) };
  const hits = new Set();
  const hooks = active => mutationSwitch({
    active, hit(id) { if (active === null) hits.add(id); }, infect() {}, outcome() {},
  });
  assert.deepEqual(observe(subject, originals), expected);
  assert.deepEqual(observe(subject, switched, hooks(null)), expected);
  assert.ok(hits.has(194));
  for (const [i, { number }] of mutants.entries()) {
    const oracles = observe(subject, switched, hooks(number));
    const tenkei = observe(subject, { ...originals, [file]: compile(file, changes[i]) });
    assert.deepEqual(oracles, number === 194 ? [trace(5, 8), trace(7, 10)] : expected);
    assert.deepEqual(tenkei, oracles);
    console.log("Saved callback", number, hits.has(number) ? "reached" : "unreached", JSON.stringify(tenkei));
  }
}
