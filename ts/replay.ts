import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { Playbook } from "./playbook.ts";
import type { Observation, SaveRequest } from "./playbook.ts";

type Command = { tag: "Save"; request: SaveRequest } | { tag: "Revoke" };
type Step = { command: Command; expected: Observation };
type Trace = { initial: Observation; steps: Step[] };

function record(value: unknown, field: string): Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`Expected a record for ${field}`);
  }
  return value as Record<string, unknown>;
}

function text(value: unknown, field: string): string {
  if (typeof value !== "string") throw new Error(`Expected a string for ${field}`);
  return value;
}

function integer(value: unknown, field: string): number {
  const raw = text(record(value, field)["#bigint"], field);
  const parsed = Number(raw);
  if (!/^(0|[1-9]\d*)$/.test(raw) || !Number.isSafeInteger(parsed)) {
    throw new Error(`Expected a safe, nonnegative ITF integer for ${field}`);
  }
  return parsed;
}

function unit(value: unknown, field: string): void {
  const tuple = record(value, field)["#tup"];
  if (!Array.isArray(tuple) || tuple.length !== 0) {
    throw new Error(`Expected an empty ITF tuple for ${field}`);
  }
}

function command(value: unknown): Command {
  const variant = record(value, "command");
  switch (variant.tag) {
    case "Revoke":
      unit(variant.value, "Revoke");
      return { tag: "Revoke" };
    case "Save": {
      const request = record(variant.value, "Save request");
      return {
        tag: "Save",
        request: {
          operationId: text(request.operationId, "operationId"),
          expectedRevision: integer(request.expectedRevision, "expectedRevision"),
          name: text(request.name, "request name"),
        },
      };
    }
    default:
      throw new Error("Unknown ITF command");
  }
}

function responseRevision(value: unknown): number | null {
  const variant = record(value, "response");
  switch (variant.tag) {
    case "NoReceipt":
      unit(variant.value, "NoReceipt");
      return null;
    case "ReceiptRevision":
      return integer(variant.value, "receipt revision");
    default:
      throw new Error("Unknown ITF response");
  }
}

function observation(value: unknown): Observation {
  const raw = record(value, "observation");
  return {
    status: integer(raw.status, "status"),
    code: text(raw.code, "code"),
    responseRevision: responseRevision(raw.response),
    revision: integer(raw.revision, "revision"),
    version: integer(raw.version, "version"),
    name: text(raw.name, "observed name"),
    auditCount: integer(raw.auditCount, "auditCount"),
  };
}

function readTrace(path: string): Trace {
  const trace = record(JSON.parse(readFileSync(path, "utf8")), "trace");
  const meta = record(trace["#meta"], "trace metadata");
  if (meta.format !== "ITF" || meta.status !== "ok") {
    throw new Error("Expected a successful Quint ITF trace");
  }
  if (!Array.isArray(trace.states) || trace.states.length < 2) {
    throw new Error("Expected an initial state and at least one step");
  }
  const [initial, ...states] = trace.states.map((state) => record(state, "state"));
  const start = record(initial.command, "initial command");
  if (start.tag !== "Start") throw new Error("Expected Start as the initial command");
  unit(start.value, "Start");
  return {
    initial: observation(initial.observation),
    steps: states.map((state) => ({
      command: command(state.command),
      expected: observation(state.observation),
    })),
  };
}

function replay(file: string, comparator: string, injectFault: boolean): number {
  const { initial, steps } = readTrace(file);
  const playbook = new Playbook(injectFault);
  const expected = [initial, ...steps.map((step) => step.expected)];
  const actual = [playbook.initialObservation(), ...steps.map(({ command }) =>
    command.tag === "Save" ? playbook.save(command.request) : playbook.revoke(),
  )];

  const result = spawnSync(comparator, ["compare"], {
    input: JSON.stringify({ expected, actual }),
    encoding: "utf8",
  });
  if (result.error) throw result.error;
  if (result.status === null) throw new Error(`Comparator terminated by ${result.signal}`);
  process.stdout.write(result.stdout);
  process.stderr.write(result.stderr);
  return result.status;
}

try {
  const [file, comparator, fault, ...extra] = process.argv.slice(2);
  if (!file || !comparator || extra.length > 0 || (fault && fault !== "--allow-revoked-replay")) {
    throw new Error("Usage: node ts/replay.ts <trace> <tenkei binary> [--allow-revoked-replay]");
  }
  process.exitCode = replay(file, comparator, fault === "--allow-revoked-replay");
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
}
