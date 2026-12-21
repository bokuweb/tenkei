import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import ts from "typescript";

export function compareTypes(pkg, deps, tenkei = resolve(import.meta.dirname, "../../npm/dist/npm/vitest.d.ts")) {
  const compat = resolve(tenkei, "../compat.d.ts");
  const file = "tests/property-inference.test-d.ts";
  const source = readFileSync(join(pkg, file), "utf8");
  const subject = '"../../npm/dist/npm/vitest.js"';
  const imports = "'../src/index.js'";
  assert.equal(source.split(imports).length, 3);
  const tmp = mkdtempSync(join(pkg, "inference-"));
  function check(entry) {
    const test = join(tmp, "property-inference.test-d.ts");
    const path = relative(tmp, entry).replaceAll("\\", "/").replace(/\.d\.ts$/, ".js");
    writeFileSync(test, source.replaceAll(imports, JSON.stringify(path)));
    const contracts = ["upstream-types-contract.ts"];
    if (entry === tenkei) contracts.push("portable-types-contract.ts");
    if (entry === compat) contracts.push("compat-types-contract.ts");
    const probes = contracts.map(name => {
      const contract = readFileSync(new URL(name, import.meta.url), "utf8");
      const specifier = name === "compat-types-contract.ts" ? subject.replace("vitest", "compat") : subject;
      assert.equal(contract.split(specifier).length, 2);
      const probe = join(tmp, name);
      writeFileSync(probe, contract.replace(specifier, JSON.stringify(path)));
      return probe;
    });
    const program = ts.createProgram([test, ...probes], {
      target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext,
      moduleResolution: ts.ModuleResolutionKind.Bundler, strict: true, skipLibCheck: true, noEmit: true,
      noImplicitReturns: true, noUncheckedIndexedAccess: true, noUnusedLocals: true,
    });
    assert.ok(program.getSourceFile(entry), entry);
    const diagnostics = ts.getPreEmitDiagnostics(program);
    if (diagnostics.length) console.error(ts.formatDiagnostics(diagnostics, {
      getCurrentDirectory: () => tmp, getCanonicalFileName: name => name, getNewLine: () => "\n",
    }));
    const contractDiagnostics = diagnostics.filter(d => d.file && probes.includes(d.file.fileName)).length;
    return { diagnostics: diagnostics.length - contractDiagnostics, contractDiagnostics };
  }
  try {
    return { file, tanstack: check(join(deps, "@tanstack/oracles/dist/esm/index.d.ts")), tenkei: check(tenkei), compat: check(compat) };
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}
