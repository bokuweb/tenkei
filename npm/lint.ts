import { readFileSync } from "node:fs";
import { basename, relative, resolve } from "node:path";
import { parseArgs } from "node:util";
import { projectModules } from "./lint-modules.ts";
import { loadTenkei } from "./node.ts";

type Finding = { line: number; rule: string; id: string; message: string };
type Issue = { line: number; message: string };
type TestPackages = Record<string, string | Record<string, string>>;

/** The rules that report the same problem as a check of `analyzeOracleSource`. */
const replacedBy: Record<string, string[]> = {
  "disabled or focused test": ["no-disabled"],
  "empty test": ["no-unit-test"],
  "register generated histories with oracleProperty": ["oracle-property-only"],
  "undefined seed prevents replay": ["replayable-seed"],
  "missing seed prevents replay": ["replayable-seed"],
  "model or check depends on the system clock": ["pure-model", "replayable-seed"],
  "model, check or seed depends on ambient time or randomness": ["pure-model", "replayable-seed"],
  "expected probing && globalThis.__oracleProbe?.('package#name', condition)": ["probe-form"],
  "oracle checks cannot be disabled inline": ["no-oracle-disable"],
};
const toolConfig = /^((eslint|vite|vitest)\.(.*\.)?config\..*|.*\.oracle\.config\..*)$/;

/** The rules that apply to a file, chosen by its path as the ESLint plugin's configs do. */
export function rulesFor(file: string) {
  const path = relative(process.cwd(), resolve(file)).replaceAll("\\", "/");
  const name = basename(path);
  const oracle = name.includes("oracle");
  // A test may install the probe that it observes. The plugin reads only `src` for probes.
  const installsProbe = oracle || /\.(test|spec)\./.test(name);
  return {
    oracle: oracle && !toolConfig.test(name),
    probes: !toolConfig.test(name) && (!installsProbe || path.split("/").includes("src")),
  };
}

/** `name=framework`, or `name=export:test,export:suite`. */
function testPackage(option: string): [string, string | Record<string, string>] {
  const at = option.indexOf("=");
  const [name, value] = [option.slice(0, at), option.slice(at + 1)];
  if (at < 1 || !value) throw new Error("--test-package must be <package>=<framework> or <package>=<export>:<test or suite>,...");
  const roles = value.split(",").map(entry => /^([^:]+):(test|suite)$/.exec(entry));
  return [name, roles.every(role => role) ? Object.fromEntries(roles.map(role => [role![1], role![2]])) : value];
}

function parseIssue(text: string): Issue {
  const at = text.indexOf(": ");
  return { line: Number(text.slice(0, at)), message: text.slice(at + 2) };
}

export async function runLint(args: string[]) {
  const usage = `Usage: tenkei lint [--law-block] [--env-prefix <name>] [--implementation-module <path>]
  [--replay-witness-module <path>] [--test-package <package>=<framework or export:test,...>]
  [--non-test-package <package>] [--unknown-sources <report or test>] <file>...`;
  const { values, positionals: files } = parseArgs({ args, allowPositionals: true, options: {
    help: { type: "boolean" },
    "law-block": { type: "boolean", default: false },
    "env-prefix": { type: "string", default: "ORACLE" },
    "implementation-module": { type: "string", multiple: true, default: [] },
    "replay-witness-module": { type: "string", multiple: true, default: [] },
    "unknown-sources": { type: "string", default: "report" },
    "test-package": { type: "string", multiple: true, default: [] },
    "non-test-package": { type: "string", multiple: true, default: [] },
  } });
  if (values.help) return console.log(usage);
  if (!files.length) throw new Error("Expected a JavaScript or TypeScript file");
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(values["env-prefix"])) throw new Error("--env-prefix must be an environment variable prefix");
  if (!["report", "test"].includes(values["unknown-sources"])) throw new Error("--unknown-sources must be report or test");
  const testPackages: TestPackages = Object.fromEntries(values["test-package"].map(testPackage));
  const wasm = await loadTenkei();
  const issues = files.flatMap(file => {
    const source = readFileSync(file, "utf8");
    const settings = {
      ...rulesFor(file),
      envPrefix: values["env-prefix"],
      implementationModules: values["implementation-module"],
      replayWitnessModules: values["replay-witness-module"],
      unknownSources: values["unknown-sources"],
      testPackages,
      nonTestPackages: values["non-test-package"],
    };
    const modules = projectModules();
    const analysis: { issues: string[] } = JSON.parse(wasm.analyzeOracleSource(file, source));
    const declared: string[] = JSON.parse(wasm.lintOracleDeclarations(file, source, values["law-block"]));
    const findings: Finding[] = JSON.parse(
      wasm.lintOracleRules(resolve(file), source, JSON.stringify(settings), modules.resolve, modules.read));
    const isReplaced = ({ line, message }: Issue) =>
      findings.some(finding => finding.line === line && replacedBy[message]?.includes(finding.rule));
    return [
      ...analysis.issues.map(parseIssue).filter(issue => !isReplaced(issue)),
      ...declared.map(parseIssue),
      ...findings.map(({ line, rule, message }) => ({ line, message: `${message} (oracle/${rule})` })),
    ].sort((a, b) => a.line - b.line).map(({ line, message }) => `${file}:${line}: ${message}`);
  });
  if (issues.length) throw new Error(issues.join("\n"));
  console.log(`Checked ${files.length} files.`);
}
