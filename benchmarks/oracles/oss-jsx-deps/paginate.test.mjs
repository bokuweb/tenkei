import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { afterAll, test } from "vitest";
import fc from "fast-check";

const require = createRequire(import.meta.url);
const React = require("react");
const { renderToStaticMarkup } = require("react-dom/server");
const release = process.env.VERSION;
if (!["paginate800", "paginate801", "paginate802", "paginate803"].includes(release)) {
  throw new Error("Run node benchmarks/oracles/oss-jsx-history.mjs");
}
const Pagination = require(release).default;
const local = process.env.ENGINE === "tenkei";
const api = local ? await import("../../../npm/dist/npm/oracle-core.js") : await import("@tanstack/oracles");
const id = process.env.ORACLE_PROPERTY;
const noMargin = id === "last" || id === "first";
const source = fc.constant(noMargin
  ? { pageCount: 2, initialPage: id === "last" ? 1 : 0, pageRangeDisplayed: 1, marginPagesDisplayed: 0 }
  : { pageCount: 6, initialPage: 3, pageRangeDisplayed: 1, marginPagesDisplayed: 1 });
const record = { calls: 0, checks: 0 };
afterAll(() => writeFileSync(process.env.RECORD, JSON.stringify(record)));

api.oracleProperty({
  id,
  law: {
    statement: noMargin ? "The selected page renders with its one-based number" : "A gap of one page renders as a numbered link",
    authority: noMargin ? "react-paginate #396" : "react-paginate #395",
    limits: "One server render, only numeric page links",
  },
  histories: {
    arbitrary: local ? api.fastCheckCampaign(params => fc.sample(source, params)) : source,
    runs: 1, fixedSeeds: [],
  },
  driver(props, publish) {
    record.calls++;
    record.input = props;
    let actual;
    try {
      const html = renderToStaticMarkup(React.createElement(Pagination, props));
      const links = noMargin ? /aria-current="page"[^>]*>(\d+)<\/a>/g : />(\d+)<\/a>/g;
      actual = Array.from(html.matchAll(links), m => Number(m[1]));
    } catch (error) {
      if (!noMargin || !(error instanceof TypeError) || !error.message.includes("display")) throw error;
      actual = "TypeError reading display";
    }
    publish("pages", actual);
  },
  model: props => noMargin ? [props.initialPage + 1] : [1, 4, 5, 6],
  check(_, trace, expected) {
    record.checks++;
    record.actual = trace[0].value;
    record.expected = expected;
    const observe = pages => id === "count" ? pages.length : JSON.stringify(pages);
    const failure = api.differs("pages", id, observe(record.actual), observe(expected));
    if (failure) record.index = 0;
    return failure ?? api.pass;
  },
}, (title, body, timeout) => test(title, body, timeout));
