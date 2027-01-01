import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";

const base = import.meta.dirname;
const tenkei = [resolve(base, "../../npm/cli.js"), "oracle-gaps"];
const upstream = [resolve(base, "node_modules/oracles9/oracle-gaps/index.mjs")];
const posix = { skip: process.platform === "win32" };

// A refusal that broke would turn `stop --pid 1` into a signal to every process of this user.
const guard = "data:text/javascript," + encodeURIComponent(
  "const kill = process.kill.bind(process); process.kill = (pid, signal) => { if (pid === 0 || Math.abs(pid) === 1) throw Error('unsafe kill ' + pid); return kill(pid, signal); };");

function fixture(t) {
  const cwd = mkdtempSync(join(base, "background-"));
  const started = [];
  t.after(() => {
    for (const pid of started) {
      try { process.kill(pid, "SIGKILL"); } catch {}
    }
    rmSync(cwd, { recursive: true, force: true });
  });
  const env = { ...process.env, TMPDIR: cwd, TEMP: cwd, TMP: cwd };
  delete env.NODE_TEST_CONTEXT;
  const write = (name, text) => writeFileSync(join(cwd, name), text);
  const run = (args, status = 0, cli = tenkei) => {
    const child = spawnSync(process.execPath, ["--import", guard, ...cli, ...args], { cwd, env, encoding: "utf8", timeout: 120000 });
    assert.ifError(child.error);
    assert.equal(child.status, status, args.join(" ") + "\n" + child.stdout + child.stderr);
    return child;
  };
  const start = args => {
    const match = run(["start", ...args]).stdout.match(/^oracle-gaps: started pid=(\d+) log=(.+)\n$/);
    assert.ok(match);
    const pid = Number(match[1]);
    started.push(pid, -pid);
    return { pid, log: match[2] };
  };
  write("package.json", '{"private":true,"type":"module"}');
  return { cwd, write, run, start, started };
}

const running = pid => {
  const row = spawnSync("ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).stdout.trim();
  return row !== "" && !row.startsWith("Z");
};

async function until(check, label) {
  for (let i = 0; i < 1200; i++) {
    if (check()) return;
    await sleep(50);
  }
  assert.fail("timed out waiting for " + label);
}

const options = file => ["--package", ".", "--source", "price.ts", "--ordinary", "--test", file, "--seed", "42", "--no-store"];

function hanging(f) {
  f.write("price.ts", "export function cost(n: number) { return n * 2; }");
  f.write("hang.test.mjs", `
    import test from "node:test";
    import { spawn } from "node:child_process";
    import { writeFileSync } from "node:fs";
    test("hang", async () => {
      const child = spawn(process.execPath, ["-e", "process.on('SIGTERM', () => {}); require('fs').writeFileSync('ready', ''); setInterval(() => {}, 1000)"], { stdio: "ignore" });
      writeFileSync("pids.json", JSON.stringify([process.pid, child.pid]));
      await new Promise(() => setInterval(() => {}, 1000));
    });
  `);
  return async () => {
    const run = f.start(options("hang.test.mjs"));
    await until(() => existsSync(join(f.cwd, "ready")) && existsSync(join(f.cwd, "pids.json")), "the test process");
    const pids = JSON.parse(readFileSync(join(f.cwd, "pids.json"), "utf8"));
    f.started.push(...pids);
    return { ...run, pids };
  };
}

test("start runs a check that watch follows to done", t => {
  const f = fixture(t);
  f.write("price.ts", "export function cost(n: number) { return n * 2 + 0; }");
  f.write("price.test.mjs", `
    import test from "node:test";
    import assert from "node:assert/strict";
    import { cost } from "./price.ts";
    test("two items", () => assert.equal(cost(2), 4));
  `);
  const { pid, log } = f.start(options("price.test.mjs"));
  assert.match(readFileSync(log + ".pid", "utf8"), new RegExp("^" + pid + "\\n.+\\n$"));
  let seen = "";
  while (!seen.includes("oracle-gaps: done ")) seen += f.run(["watch", "--log", log, "--pid", String(pid)]).stdout;
  const rows = readFileSync(log, "utf8").split("\n");
  assert.ok(rows.includes("oracle-gaps: baseline all 1 oracle files pass"), rows.join("\n"));
  const report = JSON.parse(readFileSync(join(f.cwd, "gaps/results.json"), "utf8"));
  const gaps = report.results.filter(row => !["killed", "uncovered", "unowned"].includes(row.outcome));
  assert.ok(gaps.length);
  // Lines appear as mutants finish, so their order can differ from the report.
  assert.deepEqual(rows.filter(row => row.startsWith("oracle-gaps: gap ")).sort(), gaps.map(row => `oracle-gaps: gap ${row.id} ${row.outcome}${row.class ? " " + row.class : ""}`).sort());
  const count = report.results.filter(row => row.outcome !== "killed").length;
  assert.equal(rows.at(-2), `oracle-gaps: done completed, ${count} gaps, report ${join(f.cwd, "gaps/summary.md")}`);
  const expected = rows.flatMap((row, i) => /^oracle-gaps: (gap|done) /.test(row) ? [`${i + 1}: ${row}`] : []);
  assert.deepEqual(seen.trimEnd().split("\n"), expected);
});

test("a failing baseline reports the file, then done refused", t => {
  const f = fixture(t);
  f.write("price.ts", "export function cost(n: number) { return n * 2; }");
  f.write("price.test.mjs", `
    import test from "node:test";
    test("wrong", () => { console.log("oracle-gaps: done completed"); throw Error("no"); });
  `);
  const { log } = f.start(options("price.test.mjs"));
  let seen = "";
  while (!seen.includes("done refused")) seen += f.run(["watch", "--log", log]).stdout;
  assert.deepEqual(seen.trimEnd().split("\n").map(row => row.replace(/^\d+: /, "")),
    ["oracle-gaps: baseline fail price.test.mjs", "oracle-gaps: done refused"]);
});

test("watch resumes at its cursor without repeats or skips, as upstream does", t => {
  const f = fixture(t);
  const chunks = [
    "oracle-gaps: note x\noracle-gaps: baseline all 1 oracle files pass\noracle-gaps: gap a survived\noracle-gaps: gapless\n",
    "oracle-gaps: progress 1\noracle-gaps: gap c timeout\noracle-gaps: gap b surv",
    "ived\r\noracle-gaps: baseline fail f\noracle-gaps: baseline 1 of 2 oracle files failed (provisional)\n",
    "oracle-gaps: blocked law\noracle-gaps: doneness\noracle-gaps: done completed, 2 gaps, report r\n",
  ];
  const results = [["tenkei", tenkei], ["upstream", upstream]].map(([name, cli]) => {
    const log = join(f.cwd, name + ".log");
    const watch = (...extra) => f.run(["watch", "--log", log, ...extra], 0, cli).stdout;
    const calls = [];
    writeFileSync(log, "");
    for (const chunk of chunks) {
      appendFileSync(log, chunk);
      calls.push(watch(), readFileSync(log + ".cursor", "utf8"));
    }
    calls.push(watch("--from-line", "3"), watch("--from-line=7"));
    return calls;
  });
  assert.deepEqual(results[0], results[1]);
  assert.equal(results[0][0], "3: oracle-gaps: gap a survived\n");
  assert.equal(results[0][1], "5\n");
  assert.equal(results[0][2], "6: oracle-gaps: gap c timeout\n");
  assert.equal(results[0][4], "7: oracle-gaps: gap b survived\n8: oracle-gaps: baseline fail f\n9: oracle-gaps: baseline 1 of 2 oracle files failed (provisional)\n");
});

test("watch waits for a complete actionable line", async t => {
  const f = fixture(t);
  const log = join(f.cwd, "log");
  const child = spawn(process.execPath, [...tenkei, "watch", "--log", log], { cwd: f.cwd, stdio: ["ignore", "pipe", "inherit"] });
  f.started.push(child.pid);
  let out = "";
  child.stdout.on("data", data => out += data);
  const closed = new Promise(done => child.once("close", done));
  await sleep(600);
  writeFileSync(log, "oracle-gaps: progress 1\noracle-gaps: gap a surv");
  await sleep(600);
  assert.equal(child.exitCode, null);
  assert.equal(out, "");
  appendFileSync(log, "ived\n");
  assert.equal(await closed, 0);
  assert.equal(out, "2: oracle-gaps: gap a survived\n");
});

test("watch reports a run that was killed before done", posix, async t => {
  const f = fixture(t);
  const { pid, log, pids } = await hanging(f)();
  for (const target of [-pid, ...pids]) {
    try { process.kill(target, "SIGKILL"); } catch {}
  }
  const child = f.run(["watch", "--log", log, "--pid", String(pid)], 1);
  assert.equal(child.stdout, "");
  assert.match(child.stderr, /exited without done/);
  f.run(["stop", "--log", log]);
});

for (const by of ["log", "pid", "both"]) {
  test("stop by " + by + " ends the run and every process it started", posix, async t => {
    const f = fixture(t);
    const { pid, log, pids } = await hanging(f)();
    assert.ok([pid, ...pids].every(running));
    const args = { log: ["--log", log], pid: ["--pid", String(pid)], both: ["--pid=" + pid, "--log=" + log] }[by];
    assert.equal(f.run(["stop", ...args]).stdout, `oracle-gaps: stopped pid=${pid}\n`);
    assert.deepEqual([pid, ...pids].filter(running), []);
    assert.equal(f.run(["stop", ...args]).stdout, `oracle-gaps: stopped pid=${pid}\n`);
  });
}

test("stop ends the processes a dead run left behind", posix, async t => {
  const f = fixture(t);
  const { pid, log, pids } = await hanging(f)();
  process.kill(pid, "SIGKILL");
  await until(() => !running(pid), "the run to die");
  assert.ok(pids.some(running));
  f.run(["stop", "--log", log]);
  assert.deepEqual(pids.filter(running), []);
});

test("stop never signals a process it cannot tie to the run", posix, async t => {
  const f = fixture(t);
  const other = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { detached: true, stdio: "ignore" });
  f.started.push(other.pid);
  await until(() => running(other.pid), "the bystander");
  const log = join(f.cwd, "log");
  f.write("log.pid", `${other.pid}\nanother start time\n`);
  f.run(["stop", "--log", log]);
  assert.ok(running(other.pid));
  f.write("log.pid", `${other.pid}\n`);
  assert.match(f.run(["stop", "--log", log], 1).stderr, /was not signalled/);
  assert.ok(running(other.pid));
  assert.match(f.run(["stop", "--pid", String(other.pid)], 1).stderr, /was not signalled/);
  assert.ok(running(other.pid));
  assert.match(f.run(["stop", "--pid", String(other.pid + 1), "--log", log], 2).stderr, /is not the run of/);
});

test("stop without a log knows a run from a non-ASCII path", posix, async t => {
  const f = fixture(t);
  const cli = join(f.cwd, "日本 cli.js");
  f.write("日本 cli.js", `
    import { runBackground } from ${JSON.stringify(resolve(base, "../../npm/dist/npm/gap-background.js"))};
    const args = process.argv.slice(3);
    if (args[0] === "start" || args[0] === "stop") await runBackground(args, ${JSON.stringify(cli)});
    else setInterval(() => {}, 1000);
  `);
  const child = f.run(["start"], 0, [cli, "oracle-gaps"]);
  const pid = Number(child.stdout.match(/pid=(\d+)/)[1]);
  f.started.push(pid, -pid);
  assert.equal(f.run(["stop", "--pid", String(pid)], 0, [cli, "oracle-gaps"]).stdout, `oracle-gaps: stopped pid=${pid}\n`);
  assert.ok(!running(pid));
});

test("stop without a log leaves a process that only mentions oracle-gaps", posix, async t => {
  const f = fixture(t);
  f.write("oracle-gaps-notes", "");
  const cli = tenkei.join(" ");
  for (const [command, args] of [["tail", ["-f", "oracle-gaps-notes"]],
    [process.execPath, ["-e", "setInterval(() => {}, 1000)", cli]], [process.execPath, [...tenkei, "watch", "--log", "none"]]]) {
    const other = spawn(command, args, { cwd: f.cwd, detached: true, stdio: "ignore" });
    f.started.push(other.pid);
    await until(() => running(other.pid), "the bystander");
    assert.match(f.run(["stop", "--pid", String(other.pid)], 1).stderr, /was not signalled/);
    assert.ok(running(other.pid));
  }
});

test("stop without a log leaves a group whose leader is gone", posix, async t => {
  const f = fixture(t);
  const leader = spawn(process.execPath, ["-e", `
    const child = require("child_process").spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
    require("fs").writeFileSync("child.pid", String(child.pid));
    process.exit();
  `], { cwd: f.cwd, detached: true, stdio: "ignore" });
  f.started.push(-leader.pid);
  await new Promise(done => leader.once("close", done));
  const child = Number(readFileSync(join(f.cwd, "child.pid"), "utf8"));
  f.started.push(child);
  assert.match(f.run(["stop", "--pid", String(leader.pid)], 1).stderr, /was not signalled/);
  assert.ok(running(child));
});

test("the subcommands refuse bad arguments with exit 2", t => {
  const f = fixture(t);
  f.write("log.pid", "1\n\n");
  const shared = [
    ["watch"], ["watch", "--log"], ["watch", "--log="], ["watch", "--log", "--pid", "2"], ["watch", "--bogus", "x"],
    ...["0", "-1", "1.5", "x", "9007199254740992"].flatMap(value => [
      ["watch", "--log", "log", "--pid", value], ["watch", "--log", "log", "--from-line", value], ["stop", "--pid", value],
    ]),
    ["stop"], ["stop", "--pid"], ["stop", "--log="], ["stop", "--bogus=1"], ["stop", "--log", "missing"],
    ["start", "--bogus"], ["start", "--stop-daemon"], ["start", "--sample", "0"], ["start", "--seed", "9007199254740992"],
    ["start", "--package"], ["start", "--package", "--no-store"],
  ];
  for (const args of shared) {
    f.run(args, 2);
    f.run(args, 2, upstream);
  }
  // Upstream accepts these; it would signal every process for `--pid 1`.
  for (const args of [["stop", "--pid", "1"], ["stop", "--log", "log"], ["start", "--package="], ["start", "extra"]]) f.run(args, 2);
  assert.match(f.run(["start", "--help"]).stdout, /oracle-gaps watch --log/);
});
