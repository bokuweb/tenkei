import { spawnSync } from "node:child_process";
import { Playbook } from "./playbook.ts";
import type { Observation, SaveRequest } from "./playbook.ts";

type Command = { tag: "Start" } | { tag: "Revoke" } | { tag: "Save"; value: SaveRequest };
type Trace = { law: string; commands: Command[]; expected: Observation[] };
const usage = "Usage: node examples/playbook/replay.ts <trace> <playbook binary> [--allow-revoked-replay | --driver <program> [args...]]";

function execute(program: string, args: string[], input?: string, mode: "run" | "compare" = "run") {
  const result = spawnSync(program, args, {
    input,
    timeout: 30_000,
    killSignal: "SIGKILL",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.status === null) throw new Error(`${program} terminated by ${result.signal}`);
  const stdout = new TextDecoder("utf-8", { fatal: true }).decode(result.stdout);
  if (result.stderr.length) process.stderr.write(result.stderr);
  if (result.status !== 0 && !(mode === "compare" && result.status === 1)) {
    throw new Error(`${program} exited with status ${result.status}`);
  }
  return { stdout, status: result.status };
}

function observe(commands: Command[], fault: boolean): Observation[] {
  const playbook = new Playbook(fault);
  return commands.map((command): Observation => {
    switch (command.tag) {
      case "Start": return playbook.initialObservation();
      case "Save": return playbook.save(command.value);
      case "Revoke": return playbook.revoke();
    }
  });
}

function replay(args: string[]): number {
  const [file, binary, flag, program, ...driverArgs] = args;
  if (!file || !binary) throw new Error(usage);
  if (flag === "--driver") {
    if (!program) throw new Error(usage);
  } else if (program !== undefined || (flag !== undefined && flag !== "--allow-revoked-replay")) {
    throw new Error(usage);
  }

  const { law, expected, commands }: Trace = JSON.parse(execute(binary, ["decode", file]).stdout);
  let actual: string;
  if (program) {
    actual = execute(program, driverArgs, JSON.stringify(commands)).stdout;
    if (!Array.isArray(JSON.parse(actual))) throw new Error("Expected an observation array");
  } else {
    actual = JSON.stringify(observe(commands, flag === "--allow-revoked-replay"));
  }
  const input = `{"law":${JSON.stringify(law)},"expected":${JSON.stringify(expected)},"actual":${actual}}`;
  const result = execute(binary, ["compare"], input, "compare");
  process.stdout.write(result.stdout);
  return result.status;
}

try {
  process.exitCode = replay(process.argv.slice(2));
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
