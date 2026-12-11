import { randomUUID } from "node:crypto";
import {
  closeSync, constants, fstatSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { isDeepStrictEqual, types } from "node:util";

import { RuntimeCallCut } from "./mutation.ts";
import type { ObservationRoute } from "./observation.ts";

const contextVariable = "TENKEI_ORACLE_DESCENDANT_CONTEXT";
const activeVariable = "TENKEI_ORACLE_ACTIVE_MUTATION";
const directoryPrefix = "tenkei-descendant-";
const receiptName = "counts.json";
const parentVariables = new Set([
  activeVariable,
  contextVariable,
  "TENKEI_ORACLE_RUNTIME_FILE",
  "TENKEI_ORACLE_OBSERVATIONS_FILE",
  "TENKEI_ORACLE_CALL_BUDGET_FILE",
  "TENKEI_ORACLE_CALL_CUT_FILE",
  "TENKEI_ORACLE_PROGRESS_PLAN_FILE",
  "TENKEI_ORACLE_PROGRESS_CUT_FILE",
]);

type DescendantOwner = { token: string; key: ObservationRoute; active: string | null };
type DescendantContext = { directory: string; owner: DescendantOwner };
type DescendantReceipt = { owner: DescendantOwner; counts: string };
type Telemetry = "captured" | "missing" | "invalid";
export type RuntimeDescendantResult<T> = { value: T; telemetry: Telemetry };

function childEnvironment(active: string | null): NodeJS.ProcessEnv {
  const environment = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
    !parentVariables.has(process.platform === "win32" ? name.toUpperCase() : name),
  ));
  if (active !== null) environment[activeVariable] = active;
  return environment;
}

function readReceipt(context: DescendantContext): unknown {
  const file = openSync(
    join(context.directory, receiptName),
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    if (!fstatSync(file).isFile()) throw new Error("Invalid descendant receipt");
    return JSON.parse(readFileSync(file, "utf8"));
  } finally {
    closeSync(file);
  }
}

function collect(context: DescendantContext, merge: (counts: string) => void): Telemetry {
  try {
    const receipt = readReceipt(context) as Partial<DescendantReceipt> | null;
    if (typeof receipt?.counts !== "string" || !isDeepStrictEqual(receipt.owner, context.owner)) {
      return "invalid";
    }
    merge(receipt.counts);
    return "captured";
  } catch (error) {
    if (error instanceof RuntimeCallCut) throw error;
    return typeof error === "object" && error !== null && "code" in error && error.code === "ENOENT"
      ? "missing" : "invalid";
  }
}

function remove(directory: string): void {
  try {
    rmSync(directory, { recursive: true, force: true });
  } catch {
    // Cleanup cannot replace the launch result.
  }
}

export function launchRuntimeDescendant<T>(
  key: ObservationRoute,
  active: string | null,
  launch: (env: NodeJS.ProcessEnv) => T | Promise<T>,
  merge: (counts: string) => void,
): RuntimeDescendantResult<T> | Promise<RuntimeDescendantResult<T>> {
  const environment = childEnvironment(active);
  let context: DescendantContext | undefined;
  try {
    const owner = { token: randomUUID(), key: structuredClone(key), active };
    context = { directory: mkdtempSync(join(tmpdir(), directoryPrefix)), owner };
    environment[contextVariable] = JSON.stringify(context);
  } catch {
    if (context) remove(context.directory);
    context = undefined;
  }

  const complete = (value: T): RuntimeDescendantResult<T> => {
    if (context === undefined) return { value, telemetry: "missing" };
    try {
      return { value, telemetry: collect(context, merge) };
    } finally {
      remove(context.directory);
    }
  };
  const fail = (error: unknown): never => {
    if (context) remove(context.directory);
    throw error;
  };

  let value: T | Promise<T>;
  try {
    value = launch(environment);
  } catch (error) {
    return fail(error);
  }
  return types.isPromise(value) ? value.then(complete, fail) : complete(value);
}

export function writeDescendantCounts(snapshot: () => string): boolean {
  const source = process.env[contextVariable];
  if (source === undefined) return false;
  try {
    const context = JSON.parse(source) as Partial<DescendantContext> | null;
    if (typeof context?.directory !== "string" || typeof context.owner?.token !== "string" ||
      dirname(resolve(context.directory)) !== resolve(tmpdir()) ||
      !basename(context.directory).startsWith(directoryPrefix)) return false;

    const receipt = { owner: context.owner, counts: snapshot() };
    writeFileSync(join(context.directory, receiptName), JSON.stringify(receipt), { flag: "wx", encoding: "utf8" });
    return true;
  } catch {
    return false;
  }
}
