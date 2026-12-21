import { anchorScanner, candidates } from "../../npm/dist/npm/gap-catalog.js";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { instrument } from "./node_modules/@tanstack/oracles/oracle-gaps/schemata.mjs";
import { functionsIn, ownershipView } from "./node_modules/@tanstack/oracles/oracle-gaps/owners.mjs";
import { assignKeys } from "./node_modules/@tanstack/oracles/oracle-gaps/report.mjs";

export function reference(source, text) {
  const file = ts.createSourceFile(source, text, ts.ScriptTarget.Latest, true);
  const units = functionsIn(ts, file).map(({ name, start, end }) => ({ name, start, end, owners: [] }));
  const ownership = ownershipView({ sources: [[source, units, []]], owning: [] });
  const { mutants } = instrument(ts, source, text, source);
  for (const mutant of mutants) mutant.function = ownership.at(source, mutant.position).name;
  assignKeys(mutants);
  return mutants;
}

export function catalog(wasm, source, text) {
  const normalize = anchorScanner(import.meta.dirname);
  assert.ok(normalize);
  const { edits, extra } = JSON.parse(wasm.analyzeOracleSource(source, text, normalize));
  return candidates(source, edits.concat(extra));
}

export function compareFile(wasm, source, text) {
  const upstream = reference(source, text);
  const edits = catalog(wasm, source, text);
  const keyed = edits.filter(edit => edit.legacyKey);
  const keys = new Map(keyed.map(edit => [edit.key, edit]));
  assert.equal(keys.size, keyed.length, source);
  // TypeScript reports a swap's operator. OXC replaces its binary expression.
  const file = ts.createSourceFile(source, text, ts.ScriptTarget.Latest, true);
  const swaps = new Map();
  function visit(node) {
    if (ts.isBinaryExpression(node)) swaps.set(node.operatorToken.getStart(file), node);
    ts.forEachChild(node, visit);
  }
  visit(file);
  const bytes = Buffer.from(text);
  const byte = index => Buffer.byteLength(text.slice(0, index));
  const sites = upstream.map(({ operator, key, position }) => {
    const edit = keys.get(key);
    keys.delete(key);
    const binary = operator.endsWith("-swap") && swaps.get(position);
    const matched = !!edit && (binary
      ? edit.start === byte(binary.getStart(file)) && edit.end === byte(binary.end)
      : edit.start === byte(position));
    let invalid = false;
    if (matched) {
      const changed = bytes.subarray(0, edit.start).toString() + edit.replacement + bytes.subarray(edit.end).toString();
      invalid = ts.createSourceFile(source, changed, ts.ScriptTarget.Latest).parseDiagnostics.length > 0;
    }
    return { operator, key, matched, missing: !edit, invalid };
  });
  return { sites, tenkei: edits.length, unexpected: [...keys.keys()] };
}

export function compareKeys(pkg, wasm) {
  const files = {};
  const operators = {};
  for (const name of readdirSync(join(pkg, "src")).filter(n => n.endsWith(".ts")).sort()) {
    const source = "src/" + name;
    const text = readFileSync(join(pkg, source), "utf8");
    const { sites, tenkei, unexpected } = compareFile(wasm, source, text);
    files[source] = {
      upstream: sites.length, tenkei, unexpected: unexpected.length,
      missing: sites.filter(s => s.missing).length,
      misplaced: sites.filter(s => !s.missing && !s.matched).length,
      matched: sites.filter(s => s.matched).length,
      invalidSyntax: sites.filter(s => s.invalid).length,
    };
    for (const { operator, matched } of sites) {
      const counts = operators[operator] ??= { upstream: 0, matched: 0 };
      counts.upstream++;
      if (matched) counts.matched++;
    }
  }
  return { files, operators };
}
