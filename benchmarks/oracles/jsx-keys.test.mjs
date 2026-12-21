import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";
import { loadTenkei } from "../../npm/dist/npm/node.js";
import { compareFile, reference } from "./generated-keys.mjs";

const fixtures = [
  ["render.jsx", 'export const View = ({x}) => <><b {...{ok:true}}>{x && <small>{x?.name}</small>}</b><Button onClick={() => save(x)} /></>;'],
  ["view.tsx", 'export function Card<T extends {price:number}>(p:T) { return <b data-ok={p.price >= 1}>{p.price + 1}</b>; }'],
  ["order.tsx", 'export class Row { static [ /* ] */ key(1) /* [ */ ](n:number) { return <b hidden={!n}>{n + 1}</b>; } }'],
  ["access.ts", 'class B { get [key("ok")](){ return !this.x; } set [key("ok")](v) { this.x = !v; } [key(1)] = () => true; }'],
  ["properties.js", 'const keys = { "__proto__": null, ["__proto__"]: true, ["other"]: false };'],
  ["factory.js", 'const o = { [a + 1]() { return f(); }, [b + 2]: () => true, ["quoted"]: x => x + 1, "foo": () => true };'],
  ["computed.tsx", 'const C = (p) => <b>{p /* x */ ?.value ?? p?.[name()]}</b>;'],
  ["events.tsx", 'const C = () => <div><button onClick={() => f()}/><button onClick={() => f()}/></div>;'],
  ["class.tsx", 'class C { *[Symbol.iterator]() { while (this.ready()) yield <span/>; } }'],
  ["html.jsx", 'function C(){return <div>{ /* hello */ true ? <p>{fn(3)}</p> : <i/>}</div>}'],
  ["component.jsx", 'function C(props) { return <div>{props.onReady?.(true) && <b/>}</div>; }'],
  ["double.tsx", 'const C = () => <Button disabled={!!enabled} aria-label={label?.trim()} />;'],
  ["numeric.tsx", 'function C(){ return <p>{1?.toString()}</p>; }'],
  ["accessor.ts", 'class C { accessor foo = (x:number) => x + 1; }'],
  ["attr.tsx", 'export const view = <Panel actions={{ [getName()]: () => go() }} visible={true} />;']
];

test("JSX expressions and computed names match upstream keys, locations and parse after replacement", async () => {
  const wasm = await loadTenkei();
  for (const [file, text] of fixtures) {
    const { sites, unexpected } = compareFile(wasm, file, text);
    assert.ok(sites.length, file);
    assert.deepEqual(unexpected, [], file);
    assert.deepEqual(sites.filter(s => !s.matched || s.invalid), [], file);
  }
});

test("both CLIs mutate a rendered child inside a computed TSX method", t => {
  const cwd = mkdtempSync(join(import.meta.dirname, "jsx-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const write = (file, content) => writeFileSync(join(cwd, file), content);
  write("package.json", '{"name":"render-test","private":true,"type":"module"}');
  write("vitest.config.mjs", 'export default {test:{include:["view.oracle.test.tsx"]}}');
  const file = "view.tsx";
  const text = `
    /** @jsxRuntime classic */
    const React = { createElement: (tag, props, child) => child };
    export class Price {
      static ["total"](n: number) { return <b>{n + 1}</b>; }
    }
  `;
  write(file, text);
  const key = reference(file, text).find(m => m.operator === "arithmetic-swap").key;
  assert.match(key, /#Price\.\["total"\]:arithmetic-swap:/);
  for (const [engine, bin, entry] of [
    ["tanstack", "node_modules/@tanstack/oracles/oracle-gaps/index.mjs", "@tanstack/oracles"],
    ["tenkei", "../../npm/oracle-gaps.js", "../../../npm/dist/npm/compat.js"],
  ]) {
    write("view.oracle.test.tsx", `
      import { oracleProperty, pass, differs } from "${entry}";
      import { Price } from "./view.tsx";
      oracleProperty({
        id: "price", owns: ["view.tsx"],
        law: { statement: "Render price including fee", authority: "price list", limits: "one item" },
        histories: [2, 3], model: n => n + 1,
        driver(n, observe) { observe("total", Price.total(n)); },
        check(_, trace, expected) { return differs("total", "price", trace[0].value, expected) ?? pass; },
      });
    `);
    const run = spawnSync(process.execPath, [resolve(import.meta.dirname, bin),
      "--package", ".", "--source", file, "--seed", "42", "--config", "vitest.config.mjs",
      "--no-store", "--only", key, "--out", engine], { cwd, encoding: "utf8", timeout: 120000 });
    assert.ifError(run.error);
    assert.equal(run.status, 0, run.stdout + run.stderr);
    const { results } = JSON.parse(readFileSync(join(cwd, engine, "results.json")));
    assert.deepEqual(results.map(r => [r.key, r.outcome]), [[key, "killed"]]);
    assert.equal(readFileSync(join(cwd, file), "utf8"), text);
  }
});

test("JSX in JavaScript keeps the original file name in keys and supports work counters", async () => {
  const wasm = await loadTenkei();
  const file = "src/View.js";
  const text = "const View = x => <b>{x + 1}</b>;";
  const { sites, unexpected } = compareFile(wasm, file, text);
  assert.equal(sites.length, 1);
  assert.ok(sites[0].key.startsWith(file + "#View:"));
  assert.ok(sites[0].matched && !sites[0].invalid);
  assert.deepEqual(unexpected, []);
  assert.match(wasm.instrumentOracleWork(file, text), /__tenkeiGapEvaluation\(\)/);
  for (const analyze of [wasm.analyzeOracleSource, wasm.instrumentOracleWork]) {
    assert.throws(() => analyze(file, "const Bad = <b>;"), /View\.js/);
    assert.throws(() => analyze("View.ts", text), /View\.ts/);
  }
});
