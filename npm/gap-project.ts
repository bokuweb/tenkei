import { createRequire } from "node:module";
import { resolve } from "node:path";
import type { Diagnostic, FormatDiagnosticsHost } from "typescript";
import type { Patch } from "./gap-hook.ts";

export function projectCheck(config: string) {
  const ts: typeof import("typescript") = createRequire(config)("typescript");
  const format: FormatDiagnosticsHost = {
    getCanonicalFileName: name => name,
    getCurrentDirectory: ts.sys.getCurrentDirectory,
    getNewLine: () => "\n",
  };
  function fail(error: Diagnostic): never {
    throw new Error(ts.formatDiagnostics([error], format));
  }
  const project = ts.getParsedCommandLineOfConfigFile(config, { noEmit: true, noCheck: false }, {
    ...ts.sys, onUnRecoverableConfigFileDiagnostic: fail,
  });
  if (!project) throw new Error("Cannot load " + config);
  if (project.errors.length) fail(project.errors[0]);
  const { fileNames: rootNames, options, projectReferences } = project;
  const baseline = ts.createProgram({ rootNames, options, projectReferences });
  const errors = ts.getPreEmitDiagnostics(baseline);
  if (errors.length) fail(errors[0]);
  return (patch: Patch) => {
    const original = baseline.getSourceFile(patch.file);
    if (!original || original.isDeclarationFile) throw new Error("No implementation in project for " + patch.file);
    const host = ts.createCompilerHost(options);
    const read = host.readFile;
    let applied = false;
    host.readFile = file => {
      if (resolve(file) !== resolve(original.fileName)) return read(file);
      applied = true;
      return patch.body;
    };
    const program = ts.createProgram({ rootNames, options, projectReferences, host });
    const [error] = ts.getPreEmitDiagnostics(program);
    if (!applied) throw new Error("TypeScript did not read " + patch.file);
    if (error) return ts.formatDiagnostics([error], format).trim();
  };
}
