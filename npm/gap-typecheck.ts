import { execFile } from "node:child_process";
import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve, sep } from "node:path";

/** Node and Vitest remove types without checking them. */
export type TypeNotes = { uncovered: string[]; diagnostics: string[]; skipped: string[] };

const real = (path: string) => {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
};

/** Report what the project's own TypeScript says about test files. Nothing here stops a check. */
export async function typeNotes(pkg: string, files: string[], config = "tsconfig.json"): Promise<TypeNotes> {
  const notes: TypeNotes = { uncovered: [], diagnostics: [], skipped: [] };
  const sources = new Set(files.filter(file => /\.[cm]?tsx?$/.test(file)).map(file => real(join(pkg, file))));
  const root = join(pkg, config);
  if (!sources.size || !existsSync(root)) return notes;
  let compiler: string;
  try {
    const manifest = createRequire(join(real(pkg), "package.json")).resolve("typescript/package.json");
    compiler = join(dirname(manifest), JSON.parse(readFileSync(manifest, "utf8")).bin.tsc);
  } catch {
    return notes;
  }
  // The compiler is a program of its own, because TypeScript 7 has no JavaScript interface.
  const tsc = (args: string[]) => new Promise<string>((done, fail) => {
    execFile(process.execPath, [compiler, ...args], { cwd: pkg, maxBuffer: 64 << 20, timeout: 120_000 }, (error, stdout, stderr) => {
      // It ends with a number for every problem in the source.
      if (error && typeof error.code !== "number") fail(error);
      else done(stdout || stderr);
    });
  });
  const name = (path: string) => relative(real(pkg), path).split(sep).join("/");
  const left = new Set(sources);
  const configs = [root];
  for (const path of configs) {
    try {
      const text = await tsc(["-p", path, "--showConfig"]);
      if (!text.startsWith("{")) {
        notes.skipped.push(`${name(real(path))}: ${text.trim().split("\n")[0]}`);
        continue;
      }
      const { files = [], references = [] }: { files?: string[]; references?: { path: string }[] } = JSON.parse(text);
      for (const { path: reference } of references) {
        const target = resolve(dirname(path), reference);
        const file = statSync(target, { throwIfNoEntry: false })?.isDirectory() ? join(target, "tsconfig.json") : target;
        if (existsSync(file) && !configs.includes(file)) configs.push(file);
      }
      const covered = new Set(files.map(file => real(resolve(dirname(path), file))).filter(file => left.delete(file)));
      if (!covered.size) continue;
      const output = await tsc(["-p", path, "--noEmit", "--incremental", "false", "--composite", "false",
        "--emitDeclarationOnly", "false", "--skipLibCheck", "--pretty", "false"]);
      for (const line of output.split("\n")) {
        const [, file, place, message] = line.match(/^(.+?)\((\d+),\d+\): error (TS\d+: .*)$/) ?? [];
        const source = file && real(resolve(pkg, file));
        if (source && covered.has(source)) notes.diagnostics.push(`${name(source)}:${place} ${message.trim()}`);
        else if (/^error TS/.test(line)) notes.skipped.push(`${name(real(path))}: ${line.trim()}`);
      }
    } catch (error) {
      notes.skipped.push(`${name(real(path))}: ${String(error).split("\n")[0]}`);
    }
  }
  notes.uncovered = [...left].map(name).sort();
  return notes;
}

export const noteLines = ({ uncovered, diagnostics, skipped }: TypeNotes) => [
  ...skipped.map(text => "TypeScript could not check " + text),
  ...uncovered.map(file => file + " is in no TypeScript project, so its types are not checked"),
  ...diagnostics,
];
