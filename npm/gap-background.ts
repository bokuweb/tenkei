import { execFileSync, spawn, spawnSync, type ExecFileSyncOptionsWithStringEncoding } from "node:child_process";
import { closeSync, mkdtempSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { parseGapOptions, runGaps } from "./gaps.ts";

const actionable = /^oracle-gaps: (baseline (fail|\d+ of \d+ oracle files? failed)|blocked|gap|done)( |$)/;
const windows = process.platform === "win32";
const slashes = (path: string) => windows ? path.replaceAll("\\", "/") : path;

function parseOptions(command: string, args: string[], keys: string[]) {
  const options: Record<string, string> = {};
  for (let i = 0; i < args.length; i++) {
    const at = args[i].indexOf("=");
    const key = at < 0 ? args[i] : args[i].slice(0, at);
    if (!keys.some(name => key === "--" + name)) throw Error(`Unknown ${command} option ${args[i]}`);
    const value = at < 0 ? args[++i] : args[i].slice(at + 1);
    if (!value || value.startsWith("--")) throw Error(`${command} ${key} has no value`);
    options[key.slice(2)] = value;
  }
  return options;
}

function whole(value: string | undefined, option: string, min = 1) {
  if (value === undefined) return;
  if (!/^[1-9]\d*$/.test(value) || !Number.isSafeInteger(Number(value)) || Number(value) < min) {
    throw Error(`Invalid ${option} ${value}`);
  }
  return Number(value);
}

function read(file: string) {
  try {
    return readFileSync(file, "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return "";
    throw error;
  }
}

/** A negative pid asks about a POSIX process group. */
function alive(pid: number) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

// The start time tells a run from a later process that was given the same pid.
function inspect(pid: number): { started: string; command: string; exited: boolean } | undefined {
  try {
    if (process.platform === "linux") {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
      return { started: fields[19], command: readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " "), exited: fields[0] === "Z" };
    }
    const options: ExecFileSyncOptionsWithStringEncoding = { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], env: { ...process.env, LC_ALL: "", LC_TIME: "C", LC_CTYPE: "UTF-8", TZ: "UTC" } };
    if (windows) {
      const [started, ...command] = execFileSync("powershell", ["-NoProfile", "-Command",
        `$p = Get-CimInstance Win32_Process -Filter 'ProcessId=${pid}'; if ($p) { $p.CreationDate.ToFileTimeUtc(); $p.CommandLine }`], options).trim().split(/\r?\n/);
      return started ? { started, command: command.join(" "), exited: false } : undefined;
    }
    const row = execFileSync("ps", ["-ww", "-o", "stat=,lstart=,command=", "-p", String(pid)], options)
      .match(/^\s*(\S+)\s+(\S+\s+\S+\s+\S+\s+\S+\s+\S+)\s+(.*)/);
    return row ? { started: row[2], command: row[3], exited: row[1].startsWith("Z") } : undefined;
  } catch {
    return undefined;
  }
}

function record(log: string) {
  const [pid, started = ""] = read(log + ".pid").split("\n");
  return /^[1-9]\d*$/.test(pid) && Number.isSafeInteger(Number(pid)) ? { pid: Number(pid), started } : undefined;
}

async function start(args: string[], cli: string) {
  const options = parseGapOptions(args);
  if (options.help) return runGaps(["--help"]);
  if (options["stop-daemon"]) throw Error("start runs a check. Use oracle-gaps --stop-daemon without start");
  for (const [key, value] of Object.entries(options)) {
    if ([value].flat().includes("")) throw Error(`--${key} has no value`);
  }
  const log = join(mkdtempSync(join(tmpdir(), "oracle-gaps-")), "log");
  const fd = openSync(log, "a");
  let child;
  try {
    child = spawn(process.execPath, [cli, "oracle-gaps", ...args], { detached: true, windowsHide: true, stdio: ["ignore", "ignore", fd] });
  } finally {
    closeSync(fd);
  }
  await new Promise((done, fail) => child.once("spawn", done).once("error", fail));
  child.unref();
  writeFileSync(log + ".pid", `${child.pid}\n${inspect(child.pid!)?.started ?? ""}\n`);
  console.log(`oracle-gaps: started pid=${child.pid} log=${slashes(log)}`);
}

function scan(log: string, from: number) {
  const rows = read(log).split(/\r?\n/);
  const complete = rows.length - 1;
  const lines: { line: number; text: string }[] = [];
  for (let line = from; line <= complete; line++) {
    if (actionable.test(rows[line - 1])) lines.push({ line, text: rows[line - 1] });
  }
  return { lines, next: Math.max(from, complete + 1) };
}

async function watch(args: string[]) {
  const options = parseOptions("watch", args, ["log", "pid", "from-line"]);
  if (!options.log) throw Error("watch --log is required");
  const log = resolve(options.log);
  const pid = whole(options.pid, "--pid");
  let from = whole(options["from-line"], "--from-line");
  if (from === undefined) {
    const cursor = read(log + ".cursor").trim();
    from = /^[1-9]\d*$/.test(cursor) && Number.isSafeInteger(Number(cursor)) ? Number(cursor) : 1;
  }
  const run = record(log);
  const running = () => {
    if (pid === undefined) return true;
    if (!alive(pid)) return false;
    if (run?.pid !== pid || !run.started) return true;
    const info = inspect(pid);
    return !info || !info.exited && info.started === run.started;
  };
  let seen = scan(log, from);
  while (!seen.lines.length && running()) {
    await sleep(250);
    seen = scan(log, seen.next);
  }
  // The run may have written its last line between the read and its death.
  if (!seen.lines.length) seen = scan(log, seen.next);
  for (const { line, text } of seen.lines) console.log(`${line}: ${text}`);
  try {
    writeFileSync(log + ".cursor", seen.next + "\n");
  } catch (error) {
    console.error("oracle-gaps: cannot keep the cursor: " + (error as Error).message);
  }
  if (!seen.lines.length) {
    console.error("oracle-gaps: watch exited without done");
    process.exitCode = 1;
  }
}

async function gone(target: number) {
  for (let waited = 0; alive(target) && waited < 3000; waited += 50) await sleep(50);
  return !alive(target);
}

async function end(pid: number) {
  // Windows has no process groups: taskkill follows parents from a live root.
  if (windows) {
    if (alive(pid)) spawnSync("taskkill", ["/T", "/F", "/PID", String(pid)], { stdio: "ignore" });
    return gone(pid);
  }
  for (const signal of ["SIGTERM", "SIGKILL"] as const) {
    if (!alive(-pid)) break;
    try {
      process.kill(-pid, signal);
    } catch {}
    if (await gone(-pid)) break;
  }
  // A live pid without its own group is not a run this command started.
  // An ended run stays a zombie until its parent collects it.
  return !alive(-pid) && !alive(pid) || !!inspect(pid)?.exited;
}

/** The command line that start gives a run. */
function isRun(command: string, cli: string) {
  const prefix = `${process.execPath} ${cli} oracle-gaps`;
  const line = (windows ? command.replaceAll('"', "") : command).trim() + " ";
  return line.startsWith(prefix + " ") && !/^ (start|watch|stop) /.test(line.slice(prefix.length));
}

async function stop(args: string[], cli: string) {
  const options = parseOptions("stop", args, ["pid", "log"]);
  // Signalling group 0 or 1 would reach the caller's own group or every process.
  let pid = whole(options.pid, "--pid", 2);
  let run;
  if (options.log) {
    const log = resolve(options.log);
    run = record(log);
    if (!run || run.pid < 2) throw Error(`stop --log ${slashes(log)} names no run`);
    if (pid !== undefined && pid !== run.pid) throw Error(`stop --pid ${pid} is not the run of ${slashes(log)}, which is pid ${run.pid}`);
    pid = run.pid;
  }
  if (pid === undefined) throw Error("stop --pid or --log is required");
  if (pid === process.pid || pid === process.ppid) throw Error(`stop --pid ${pid} is the caller, not a run`);
  const info = inspect(pid);
  // Another start time means the run ended and its pid was given away.
  const reused = !!run?.started && !!info && info.started !== run.started;
  if (!reused) {
    const ours = info
      ? run ? info.started === run.started : !info.exited && isRun(info.command, cli)
      // Without a log, a group left under this number may belong to anyone.
      : !alive(pid) && (!!run || windows || !alive(-pid));
    if (!ours || !await end(pid)) {
      console.error(`oracle-gaps: stop cannot ${ours ? "end" : "identify"} pid=${pid}${ours ? "" : " as a run, so it was not signalled"}`);
      process.exitCode = 1;
      return;
    }
  }
  console.log(`oracle-gaps: stopped pid=${pid}`);
}

export async function runBackground([command, ...args]: string[], cli: string) {
  if (command === "start") return start(args, cli);
  return command === "watch" ? watch(args) : stop(args, cli);
}
