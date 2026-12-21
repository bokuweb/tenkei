import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";

function compare(required, provided) {
  assert.ok(required.length);
  return { required: required.sort(), missing: required.filter(name => !provided.includes(name)) };
}

function help(dir, bin) {
  const usage = execFileSync(process.execPath, [join(dir, bin), "--help"], { encoding: "utf8" });
  assert.match(usage, /Usage:/i);
  return [...new Set(usage.match(/--[a-z][a-z-]*/g))];
}

export function surface({ repo, deps, pkg, vitest, env }) {
  const upstream = join(deps, "@tanstack/oracles");
  const metadata = dir => JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  const reference = metadata(upstream);
  assert.equal(reference.version, "0.0.7");
  const local = metadata(repo);
  const entries = [
    ["main", join(upstream, reference.exports["."].import.types), join(repo, local.exports["./oracles/vitest"].replace(/\.js$/, ".d.ts"))],
    ["route", join(upstream, reference.exports["./route"].import.types), join(repo, local.exports["./oracles/route"].import.replace(/\.js$/, ".d.ts"))],
  ];
  const program = ts.createProgram(entries.flatMap(([, a, b]) => [a, b]), {
    module: ts.ModuleKind.NodeNext, noEmit: true, skipLibCheck: true,
  });
  const checker = program.getTypeChecker();
  function names(path, mask) {
    const symbol = checker.getSymbolAtLocation(program.getSourceFile(path));
    return checker.getExportsOfModule(symbol).filter(exp => {
      const resolved = exp.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(exp) : exp;
      return resolved.flags & mask;
    }).map(exp => exp.name);
  }
  const declarations = {};
  for (const [entry, a, b] of entries) {
    declarations[entry] = {
      values: compare(names(a, ts.SymbolFlags.Value), names(b, ts.SymbolFlags.Value)),
      types: compare(names(a, ts.SymbolFlags.Type), names(b, ts.SymbolFlags.Type)),
    };
  }
  const file = "tests/exports.test.ts";
  writeFileSync(join(pkg, file), `
    import { expect, test } from "vitest";
    import { createRequire } from "node:module";
    import * as main from ${JSON.stringify(join(upstream, reference.exports["."].import.default))};
    import * as route from ${JSON.stringify(join(upstream, reference.exports["./route"].import.default))};
    import * as adapter from ${JSON.stringify(join(repo, local.exports["./oracles/vitest"]))};
    import * as esm from ${JSON.stringify(join(repo, local.exports["./oracles/route"].import))};
    const require = createRequire(import.meta.url);
    const cjs = require(${JSON.stringify(join(repo, local.exports["./oracles/route"].require))});
    const original = require(${JSON.stringify(join(upstream, reference.exports["./route"].require.default))});
    test("every published value has the same runtime kind", () => {
      for (const [entry, expected, actual] of [["main", main, adapter], ["route", route, esm], ["route", original, cjs]]) {
        const keys = Object.keys(expected).sort();
        expect(keys).toEqual(${JSON.stringify(declarations)}[entry].values.required);
        for (const key of keys) expect(typeof actual[key], key).toBe(typeof expected[key]);
      }
    });
  `);
  execFileSync(process.execPath, [vitest, "run", file, "--config", "inventory.mjs", "--reporter=verbose", "--reporter=json", "--outputFile.json=exports.json"],
    { cwd: pkg, env, timeout: 60000, stdio: "inherit" });
  const checks = JSON.parse(readFileSync(join(pkg, "exports.json"), "utf8"));
  assert.equal(checks.numPassedTests, 1);
  const commands = {};
  for (const [name, bin] of Object.entries(reference.bin)) {
    const target = local.bin[name];
    commands[name] = { declared: !!target, helpFlags: compare(help(upstream, bin), target ? help(repo, target) : []) };
  }
  return { version: reference.version, typescript: ts.version, runtimeKindsMatched: true, declarations, commands };
}
