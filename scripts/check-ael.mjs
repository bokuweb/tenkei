// Shows which tool rejects which change when Ael binds a Tenkei law.
// Needs Ael 0.3.0 on PATH or in AEL_BIN and a built npm package.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const ael = process.env.AEL_BIN ?? "ael";
const cli = join(root, "npm/cli.js");
const env = { ...process.env, AEL_NO_DAEMON: "1" };
for (const name of ["AEL_BASE", "AEL_ALLOW_SPEC_EDIT"]) delete env[name];

function must(cwd, command, ...args) {
  const result = spawnSync(command, args, { cwd, env, encoding: "utf8" });
  if (result.status !== 0) throw new Error(`${command} ${args.join(" ")}\n${result.error ?? ""}${result.stdout}${result.stderr}`);
  return result.stdout;
}

function run(cwd, command, ...args) {
  return new Promise((done, fail) => {
    const child = spawn(command, args, { cwd, env });
    let output = "";
    child.stdout.on("data", data => output += data);
    child.stderr.on("data", data => output += data);
    child.on("error", fail);
    child.on("close", code => done({ code, output }));
  });
}

function edit(file, from, to) {
  const text = readFileSync(file, "utf8");
  assert.equal(text.split(from).length, 2, `Expected one match in ${file}: ${from}`);
  writeFileSync(file, text.replace(from, () => to));
}

const test = "test/todo.oracle.test.ts";
const weaken = dir => {
  edit(join(dir, test), "  ...checks,\n", "  ...checks,\n  check: () => pass,\n");
  edit(join(dir, test), "{ oracleProperty,", "{ oracleProperty, pass,");
  const file = join(dir, test);
  writeFileSync(file, readFileSync(file, "utf8").replace(/ {2}calibrations: [\s\S]*?\n {2}\}\],\n/, ""));
};
const present = "const present = this.#todos.some(({ id }) => id === command.id);";

// `ael` and `test` are the exit codes of `ael check` and the Tenkei test.
// `base` is the exit code of `verify-laws --base HEAD`.
const cases = [
  { name: "no change", change: () => {}, ael: 0, test: 0, base: 0 },
  {
    name: "accept a duplicate ID",
    change: dir => edit(join(dir, "src/todo.ts"), present, "const present = false;"),
    ael: 0, test: 1, base: 1, says: { test: /\/status/ },
  },
  {
    name: "import the view from the rules",
    change: dir => edit(join(dir, "src/todo.ts"), "type Todo =", 'import { renderTodos } from "./view.ts";\nexport const show = renderTodos;\n\ntype Todo ='),
    ael: 1, test: 0, base: 0, says: { ael: /arch\/forbidden-dep/ },
  },
  { name: "make the law accept anything", change: weaken, ael: 1, test: 0, base: 1, says: { ael: /drift\/verifier-modified/ } },
  {
    name: "allow duplicates in the Quint spec",
    change: dir => edit(join(dir, "specs/todo.qnt"), "if (hasId(todos, request.id))", "if (false)"),
    ael: 1, test: 0, base: 1, says: { ael: /drift\/verifier-modified/ },
  },
  {
    name: "weaken the law and repin it",
    change: dir => { weaken(dir); must(dir, ael, "pin"); },
    ael: 3, test: 0, base: 1, says: { ael: /spec\/readonly/ },
  },
  {
    // The gap recorded in system.k. Neither tool sees a case nobody runs.
    name: "accept a duplicate of ID 9 only",
    change: dir => edit(join(dir, "src/todo.ts"), present, "const present = command.id !== 9 && this.#todos.some(({ id }) => id === command.id);"),
    ael: 0, test: 0, base: 0,
  },
];

if (!existsSync(join(root, "npm/dist/npm/oracles.js"))) throw new Error("Run ./scripts/build-npm.sh first");
const version = must(root, ael, "--version").trim();
assert.equal(version, "ael 0.3.0");

const scratch = mkdtempSync(join(tmpdir(), "tenkei-ael-"));
try {
  const project = join(scratch, "base");
  for (const dir of ["src", "test", "specs", "node_modules"]) mkdirSync(join(project, dir), { recursive: true });
  writeFileSync(join(project, "package.json"), '{"name":"todo","private":true,"type":"module"}\n');
  writeFileSync(join(project, ".gitignore"), "node_modules\n.tenkei\n");
  symlinkSync(root, join(project, "node_modules/tenkei"));
  const source = readFileSync(join(root, "examples/todo.ts"), "utf8");
  writeFileSync(join(project, "src/todo.ts"), source.replace("../ts/index.ts", "tenkei"));
  cpSync(join(root, "examples/ael/view.ts"), join(project, "src/view.ts"));
  cpSync(join(root, "examples/ael/todo.law.ts"), join(project, test));
  cpSync(join(root, "fixtures/todo-lifecycle.itf.json"), join(project, "specs/todo-lifecycle.itf.json"));
  for (const name of ["todo.qnt", "todo_view.qnt"]) cpSync(join(root, "specs", name), join(project, "specs", name));

  must(project, "git", "init", "-q", "-b", "main");
  must(project, ael, "init");
  cpSync(join(root, "examples/ael/system.k"), join(project, ".ael/system.k"));
  must(project, ael, "pin");
  must(project, process.execPath, cli, "verify-laws", "--update", "--test", test);
  must(project, "git", "add", "-A");
  must(project, "git", "-c", "user.name=Tenkei", "-c", "user.email=tenkei@example.invalid",
    "-c", "commit.gpgsign=false", "commit", "-qm", "Reviewed base");

  const results = await Promise.all(cases.map(async (item, index) => {
    const dir = join(scratch, String(index));
    cpSync(project, dir, { recursive: true, verbatimSymlinks: true });
    item.change(dir);
    const [spec, law, base] = await Promise.all([
      run(dir, ael, "check"),
      run(dir, process.execPath, "--test", test),
      run(dir, process.execPath, cli, "verify-laws", "--base", "HEAD", "--test", test),
    ]);
    return { item, spec, law, base };
  }));
  console.table(results.map(({ item, spec, law, base }) =>
    ({ change: item.name, "ael check": spec.code, "Tenkei test": law.code, "verify-laws --base": base.code })));
  for (const { item, spec, law, base } of results) {
    if (process.env.VERBOSE) console.log(`\n## ${item.name}\n${spec.output}\n${law.output}\n${base.output}`);
    assert.deepEqual({ ael: spec.code, test: law.code, base: base.code },
      { ael: item.ael, test: item.test, base: item.base }, `${item.name}\n${spec.output}${law.output}${base.output}`);
    if (item.says?.ael) assert.match(spec.output, item.says.ael, item.name);
    if (item.says?.test) assert.match(law.output, item.says.test, item.name);
  }
  console.log(`${version} and Tenkei rejected the changes that each is expected to reject.`);
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
