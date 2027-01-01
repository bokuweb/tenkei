import { createRequire } from "node:module";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { isAbsolute, join, relative, resolve, sep } from "node:path";

// Use the project's scanner for the exact spelling of templates, regexes and >=.
export function anchorScanner(pkg: string) {
  const require = createRequire(join(pkg, "package.json"));
  let compiler: string;
  try { compiler = require.resolve("typescript"); }
  catch { return undefined; }
  const ts: typeof import("typescript") = require(compiler);
  // TypeScript 7 has no scanner for JavaScript.
  if (!ts.createScanner) return undefined;
  return (text: string) => {
    const scanner = ts.createScanner(ts.ScriptTarget.Latest, true, ts.LanguageVariant.Standard, text);
    const tokens: string[] = [];
    while (scanner.scan() !== ts.SyntaxKind.EndOfFileToken) {
      if (scanner.getToken() === ts.SyntaxKind.GreaterThanToken) scanner.reScanGreaterToken();
      tokens.push(scanner.getTokenText());
    }
    return tokens.join(" ");
  };
}

export type Edit = {
  oracleKey?: string;
  /** What the text alone shows: no input shows the change, only 0 and -0 do, or only values that the annotation excludes. */
  note?: "dead code" | "signed zero" | "outside annotation";
  start: number; end: number; line: number; original: string; replacement: string; operator: string;
};

export type Candidate = Edit & {
  source: string; key: string; id: string; number?: number; endLine: number;
  legacyKey?: string; author?: string; intent?: string;
};

const hash = (value: string) => createHash("sha256").update(value).digest("hex");
const read = (file: string) => readFileSync(file, "utf8");

export function local(pkg: string, name: string) {
  const path = relative(pkg, realpathSync(resolve(pkg, name)));
  if (path === ".." || path.startsWith(".." + sep) || isAbsolute(path)) throw new Error("Outside package: " + name);
  return path.split(sep).join("/");
}

export function candidates(source: string, edits: Edit[]) {
  const duplicates = new Map<string, number>();
  return edits.map(({ oracleKey, ...edit }, index): Candidate => {
    const number = index + 1;
    const digest = hash(JSON.stringify([source, edit.operator, edit.original, edit.replacement]));
    const ordinal = duplicates.get(digest) ?? 0;
    duplicates.set(digest, ordinal + 1);
    const legacyKey = `${source}#${digest}:${ordinal}`;
    const key = oracleKey ?? legacyKey;
    return {
      ...edit, id: source + ":M" + number, number, key, source,
      legacyKey: key === legacyKey ? undefined : legacyKey,
      endLine: edit.line + edit.original.split("\n").length - 1,
    };
  });
}

export function authored(pkg: string, path: string): Candidate[] {
  const files = statSync(path).isDirectory()
    ? readdirSync(path).filter(name => name.endsWith(".json")).sort().map(name => join(path, name))
    : [path];
  const ids = new Set<string>();
  const entries: Candidate[] = [];
  for (const file of files) {
    const data = JSON.parse(read(file));
    for (const entry of Array.isArray(data) ? data : [data]) {
      for (const key of ["id", "author", "intent", "source", "find", "replace"]) {
        if (typeof entry?.[key] !== "string" || entry[key] === "") throw new Error(`Missing ${key} in ${file}`);
      }
      const id = "authored:" + entry.id;
      if (ids.has(id)) throw new Error("Duplicate mutant " + id);
      ids.add(id);
      const source = local(pkg, entry.source);
      const body = readFileSync(join(pkg, source));
      const start = body.indexOf(entry.find);
      const applies = start >= 0 && body.lastIndexOf(entry.find) === start && entry.find !== entry.replace;
      const line = applies ? body.subarray(0, start).toString().split("\n").length : 0;
      entries.push({
        id, source, key: source + "#" + id, line, endLine: line + entry.find.split("\n").length - 1,
        operator: "authored", original: entry.find, replacement: entry.replace,
        start, end: start + Buffer.byteLength(entry.find), author: entry.author, intent: entry.intent,
      });
    }
  }
  if (!entries.length) throw new Error("No authored mutations found in " + path);
  return entries;
}

export function failedKeys(path: string, pkg: string) {
  const data = JSON.parse(read(statSync(path).isDirectory() ? join(path, "results.json") : path));
  if (typeof data.provisional !== "boolean" || data.evidence?.mismatches?.length || !Array.isArray(data.results)) throw new Error("Expected a completed gap report");
  if (data.options?.noMutants) throw new Error("--gaps-of refers to a report from --no-mutants, which judged no mutant");
  if (data.options?.pkg !== undefined && realpathSync(data.options.pkg) !== pkg) {
    throw new Error("--gaps-of refers to a different package");
  }
  const keys: string[] = [];
  for (const result of data.results) {
    if (result.probeGuard || result.outcome === "killed" || result.outcome === "unowned" || result.outcome === "uncovered") continue;
    if (typeof result.key !== "string" || !result.key || typeof result.outcome !== "string") {
      throw new Error("Invalid gap report entry");
    }
    keys.push(result.key);
  }
  return keys;
}

export function changedLines(pkg: string, base: string, source: string) {
  const diff = execFileSync("git", ["diff", "--no-ext-diff", "-U0", "--end-of-options", base, "--", source], {
    cwd: pkg, encoding: "utf8",
  });
  const ranges = Array.from(diff.matchAll(/^@@ -[\d,]+ \+(\d+)(?:,(\d+))? @@/gm), match => ({
    start: Number(match[1]), end: Number(match[1]) + Number(match[2] ?? 1),
  }));
  return (candidate: Candidate) => ranges.some(({ start, end }) =>
    end > start && candidate.line < end && candidate.endLine >= start);
}

export function sample(candidates: Candidate[], seed: string, count: number) {
  const rank = (candidate: Candidate) => hash(seed + (candidate.legacyKey ?? candidate.key));
  return candidates.sort((a, b) => rank(a).localeCompare(rank(b))).slice(0, count);
}
