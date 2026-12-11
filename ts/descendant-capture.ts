import { randomUUID } from "node:crypto";
import {
  closeSync, constants, fstatSync, linkSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import * as timers from "node:timers";
import { isDeepStrictEqual, types } from "node:util";
import { threadId } from "node:worker_threads";

import { RuntimeCallCut } from "./mutation.ts";
import { withoutNodeProgressTracking } from "./node-progress.ts";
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
type Producer = { pid: number; threadId: number };
type JournalRecord = DescendantReceipt & { producer: Producer; sequence: number };
type Telemetry = "captured" | "missing" | "invalid";
export type RuntimeDescendantResult<T> = { value: T; telemetry: Telemetry };
type MergeSnapshot = (counts: string, previous?: string) => void;

const producerFile = "producer.json";
const checkpointPrefix = "checkpoint-";
const checkpointName = (sequence: number) => `${checkpointPrefix}${String(sequence).padStart(16, "0")}.json`;
const checkpointFile = /^checkpoint-\d{16}\.json$/;
const writers = new Map<string, { owner: DescendantOwner; sequence: number }>();
const { clearInterval, setInterval } = timers;

function childEnvironment(active: string | null): NodeJS.ProcessEnv {
  const environment = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
    !parentVariables.has(process.platform === "win32" ? name.toUpperCase() : name),
  ));
  if (active !== null) environment[activeVariable] = active;
  return environment;
}

function readRecord(filePath: string): unknown {
  const file = openSync(
    filePath,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    if (!fstatSync(file).isFile()) throw new Error("Invalid descendant receipt");
    return JSON.parse(readFileSync(file, "utf8"));
  } finally {
    closeSync(file);
  }
}

function isMissing(error: unknown): boolean {
  return typeof error === "object" && error !== null && "code" in error && error.code === "ENOENT";
}

function optionalRecord(filePath: string): unknown {
  try {
    return readRecord(filePath);
  } catch (error) {
    if (!isMissing(error)) throw error;
  }
}

function validProducer(producer: unknown): producer is Producer {
  return typeof producer === "object" && producer !== null &&
    "pid" in producer && typeof producer.pid === "number" &&
    Number.isSafeInteger(producer.pid) && producer.pid > 0 &&
    "threadId" in producer && typeof producer.threadId === "number" &&
    Number.isSafeInteger(producer.threadId) && producer.threadId >= 0;
}

function collector(context: DescendantContext, merge: MergeSnapshot) {
  let sequence = 0;
  let previous: string | undefined;
  let producer: Producer | undefined;
  let invalid = false;

  function validate(raw: unknown): DescendantReceipt & Partial<JournalRecord> {
    const record = raw as Partial<JournalRecord> | null;
    if (typeof record?.counts !== "string" || !isDeepStrictEqual(record.owner, context.owner)) {
      throw new Error("Invalid descendant receipt");
    }
    if (producer === undefined) {
      if (record.producer !== undefined || record.sequence !== undefined) throw new Error("Invalid legacy receipt");
    } else if (!isDeepStrictEqual(record.producer, producer)) {
      throw new Error("Invalid descendant producer");
    }
    return { ...record, owner: context.owner, counts: record.counts };
  }

  function ingest(record: DescendantReceipt): void {
    merge(record.counts, previous);
    previous = record.counts;
    sequence++;
  }

  function drainCheckpoints(terminal: number | undefined): void {
    for (;;) {
      const record = optionalRecord(join(context.directory, checkpointName(sequence)));
      if (record === undefined) return;
      const checkpoint = validate(record);
      if (producer === undefined || checkpoint.sequence !== sequence ||
        (terminal !== undefined && sequence >= terminal)) {
        throw new Error("Invalid descendant checkpoint sequence");
      }
      ingest(checkpoint);
    }
  }

  function drain(final = false): Telemetry {
    if (invalid) return "invalid";
    try {
      if (producer === undefined) {
        const claim = optionalRecord(join(context.directory, producerFile));
        if (claim !== undefined) {
          if (!validProducer(claim)) throw new Error("Invalid descendant producer");
          producer = claim;
        }
      }
      if (producer === undefined && !final) return "missing";
      const receipt = final || producer !== undefined
        ? optionalRecord(join(context.directory, receiptName)) : undefined;
      const terminal = receipt === undefined ? undefined : validate(receipt);
      if (terminal !== undefined && producer !== undefined &&
        (terminal.sequence === undefined || !Number.isSafeInteger(terminal.sequence) || terminal.sequence < sequence)) {
        throw new Error("Invalid descendant terminal sequence");
      }
      drainCheckpoints(terminal?.sequence);
      if (!final) return "missing";
      if (readdirSync(context.directory).some((file) => checkpointFile.test(file) && file >= checkpointName(sequence))) {
        throw new Error("Missing descendant checkpoint");
      }
      if (terminal === undefined) return "missing";
      if (producer !== undefined && terminal.sequence !== sequence) throw new Error("Missing descendant checkpoint");
      ingest(terminal);
      return "captured";
    } catch (error) {
      if (error instanceof RuntimeCallCut) throw error;
      invalid = true;
      return "invalid";
    }
  }

  return drain;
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
  launch: (env: NodeJS.ProcessEnv, signal: AbortSignal) => T | Promise<T>,
  merge: MergeSnapshot,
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

  const controller = new AbortController();
  let value: T | Promise<T>;
  try {
    value = launch(environment, controller.signal);
  } catch (error) {
    if (context) remove(context.directory);
    throw error;
  }
  if (context === undefined) {
    const missing = (value: T): RuntimeDescendantResult<T> => ({ value, telemetry: "missing" });
    return types.isPromise(value) ? value.then(missing) : missing(value);
  }
  const { directory } = context;
  const drain = collector(context, merge);
  const complete = (value: T): RuntimeDescendantResult<T> => ({ value, telemetry: drain(true) });
  if (!types.isPromise(value)) {
    try {
      return complete(value);
    } finally {
      remove(directory);
    }
  }

  let watcher: ReturnType<typeof setInterval>;
  const cutoff = new Promise<never>((_, reject) => {
    watcher = withoutNodeProgressTracking(() => setInterval(() => {
      try {
        drain();
      } catch (error) {
        reject(error);
        controller.abort(error);
      }
    }, 25).unref());
  });
  return Promise.race([value, cutoff]).then(complete).finally(() => {
    clearInterval(watcher);
    remove(directory);
  });
}

function publish(directory: string, name: string, record: unknown): void {
  const temporary = join(directory, `snapshot-${randomUUID()}.tmp`);
  try {
    writeFileSync(temporary, JSON.stringify(record), { flag: "wx", encoding: "utf8" });
    linkSync(temporary, join(directory, name));
  } finally {
    remove(temporary);
  }
}

export function writeDescendantCounts(snapshot: () => string, final: boolean): boolean {
  const source = process.env[contextVariable];
  if (source === undefined) return false;
  try {
    const context = JSON.parse(source) as Partial<DescendantContext> | null;
    if (typeof context?.directory !== "string" || typeof context.owner?.token !== "string" ||
      dirname(resolve(context.directory)) !== resolve(tmpdir()) ||
      !basename(context.directory).startsWith(directoryPrefix)) return false;

    const { directory, owner } = context;
    const counts = snapshot();
    let writer = writers.get(directory);
    const producer = { pid: process.pid, threadId };
    if (writer === undefined) {
      publish(directory, producerFile, producer);
      writer = { owner, sequence: 0 };
      writers.set(directory, writer);
    }
    if (!isDeepStrictEqual(writer.owner, owner)) return false;
    const record: JournalRecord = { owner, counts, producer, sequence: writer.sequence };
    publish(directory, final ? receiptName : checkpointName(writer.sequence), record);
    if (final) writers.delete(directory);
    else writer.sequence++;
    return true;
  } catch {
    return false;
  }
}
