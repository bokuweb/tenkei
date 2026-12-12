import { randomUUID } from "node:crypto";
import {
  closeSync, constants, fstatSync, linkSync, mkdtempSync, openSync, readFileSync, readdirSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import * as timers from "node:timers";
import { isDeepStrictEqual, types } from "node:util";
import { threadId } from "node:worker_threads";

import { ESM_DESCENDANT_PRELOAD_ENV } from "./esm-descendant-environment.ts";
import { RuntimeCallCut } from "./mutation.ts";
import type { RuntimeCallCutReceipt } from "./mutation.ts";
import { withoutNodeInputTracking } from "./node-input-scope.ts";
import { withoutNodeProgressTracking } from "./node-progress.ts";
import type { ObservationRoute } from "./observation.ts";

const contextVariable = "TENKEI_ORACLE_DESCENDANT_CONTEXT";
const activeVariable = "TENKEI_ORACLE_ACTIVE_MUTATION";
const directoryPrefix = "tenkei-descendant-";
const receiptName = "counts.json";
export const DESCENDANT_CALL_CUT_EXIT_CODE = 89;
const parentVariables = new Set([
  activeVariable,
  contextVariable,
  ESM_DESCENDANT_PRELOAD_ENV,
  "TENKEI_ORACLE_RUNTIME_FILE",
  "TENKEI_ORACLE_OBSERVATIONS_FILE",
  "TENKEI_ORACLE_CALL_BUDGET_FILE",
  "TENKEI_ORACLE_CALL_CUT_FILE",
  "TENKEI_ORACLE_PROGRESS_PLAN_FILE",
  "TENKEI_ORACLE_PROGRESS_CUT_FILE",
]);

type DescendantOwner = { token: string; key: ObservationRoute; active: string | null; limit?: number };
type DescendantContext = { directory: string; owner: DescendantOwner };
type DescendantTermination = { cut: RuntimeCallCutReceipt; forwarded?: true };
type DescendantReceipt = { owner: DescendantOwner; counts: string } & Partial<DescendantTermination>;
type Producer = { pid: number; threadId: number };
type JournalRecord = DescendantReceipt & { producer: Producer; sequence: number };
type Telemetry = "captured" | "missing" | "invalid";
export type RuntimeDescendantResult<T> = { value: T; telemetry: Telemetry };
type MergeSnapshot = (counts: string, previous?: string) => void;
type DescendantBudget = {
  limit: number;
  validateSnapshot: MergeSnapshot;
  mergeCutoff(counts: string, previous: string | undefined, cut: RuntimeCallCutReceipt, forwarded?: true): void;
};

const producerFile = "producer.json";
const checkpointPrefix = "checkpoint-";
const checkpointName = (sequence: number) => `${checkpointPrefix}${String(sequence).padStart(16, "0")}.json`;
const checkpointFile = /^checkpoint-\d{16}\.json$/;
const writers = new Map<string, { owner: DescendantOwner; sequence: number }>();
const { clearInterval, setInterval } = timers;

function childEnvironment(active: string | null): NodeJS.ProcessEnv {
  const environment = withoutNodeInputTracking(() =>
    Object.fromEntries(Object.entries(process.env).filter(([name]) =>
      !parentVariables.has(process.platform === "win32" ? name.toUpperCase() : name),
    )),
  );
  if (active !== null) environment[activeVariable] = active;
  return environment;
}

function readRecord(filePath: string): unknown {
  return withoutNodeInputTracking(() => {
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
  });
}

function listRecords(directory: string): string[] {
  return withoutNodeInputTracking(() => readdirSync(directory));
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
    if (record.forwarded !== undefined && (record.forwarded !== true || record.cut === undefined)) {
      throw new Error("Invalid forwarded cutoff");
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
      if (checkpoint.cut !== undefined) throw new Error("Unexpected checkpoint cutoff");
      ingest(checkpoint);
    }
  }

  function loadProducer(): void {
    if (producer !== undefined) return;
    const claim = optionalRecord(join(context.directory, producerFile));
    if (claim === undefined) return;
    if (!validProducer(claim)) throw new Error("Invalid descendant producer");
    producer = claim;
  }

  function readTerminal(): (DescendantReceipt & Partial<JournalRecord>) | undefined {
    const receipt = optionalRecord(join(context.directory, receiptName));
    if (receipt === undefined) return undefined;
    const terminal = validate(receipt);
    if (producer !== undefined &&
      (terminal.sequence === undefined || !Number.isSafeInteger(terminal.sequence) || terminal.sequence < sequence)) {
      throw new Error("Invalid descendant terminal sequence");
    }
    return terminal;
  }

  function drain(final = false): Telemetry {
    if (invalid) return "invalid";
    try {
      loadProducer();
      if (producer === undefined && !final) return "missing";
      const terminal = readTerminal();
      if (terminal?.cut !== undefined) return final ? "invalid" : "missing";
      drainCheckpoints(terminal?.sequence);
      if (!final) return "missing";
      if (listRecords(context.directory).some((file) => checkpointFile.test(file) && file >= checkpointName(sequence))) {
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

  function acceptCutoff(budget: DescendantBudget): void {
    if (invalid || context.owner.limit === undefined) return;
    try {
      loadProducer();
      const terminal = readTerminal();
      const cut = terminal?.cut;
      if (producer === undefined || terminal?.sequence === undefined || cut === undefined ||
        cut.limit !== context.owner.limit || cut.active_site !== context.owner.active ||
        !isDeepStrictEqual(cut.key, context.owner.key)) return;

      const unread = listRecords(context.directory).filter((file) =>
        checkpointFile.test(file) && file >= checkpointName(sequence),
      ).sort();
      if (unread.length !== terminal.sequence - sequence) return;
      let prior = previous;
      for (let index = 0; index < unread.length; index++) {
        if (unread[index] !== checkpointName(sequence + index)) return;
        const checkpoint = validate(readRecord(join(context.directory, unread[index])));
        if (checkpoint.sequence !== sequence + index || checkpoint.cut !== undefined) return;
        budget.validateSnapshot(checkpoint.counts, prior);
        prior = checkpoint.counts;
      }
      budget.validateSnapshot(terminal.counts, prior);
      budget.mergeCutoff(terminal.counts, previous, cut, terminal.forwarded);
    } catch (error) {
      if (error instanceof RuntimeCallCut) throw error;
    }
  }

  return { drain, acceptCutoff };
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
  budget?: DescendantBudget,
): RuntimeDescendantResult<T> | Promise<RuntimeDescendantResult<T>> {
  const { environment, context } = withoutNodeProgressTracking(() => {
    const environment = childEnvironment(active);
    let context: DescendantContext | undefined;
    try {
      const owner = { token: randomUUID(), key: structuredClone(key), active, ...(budget === undefined ? {} : { limit: budget.limit }) };
      context = { directory: mkdtempSync(join(tmpdir(), directoryPrefix)), owner };
      environment[contextVariable] = JSON.stringify(context);
    } catch {
      if (context) remove(context.directory);
      context = undefined;
    }
    return { environment, context };
  });

  const journal = context === undefined ? undefined : collector(context, merge);
  const failure = (error: unknown): never => {
    if (journal !== undefined && budget !== undefined && isDescendantCutoff(error)) {
      journal.acceptCutoff(budget);
    }
    throw error;
  };
  const controller = new AbortController();
  let value: T | Promise<T>;
  try {
    value = launch(environment, controller.signal);
  } catch (error) {
    try {
      return failure(error);
    } finally {
      if (context) remove(context.directory);
    }
  }
  if (context === undefined || journal === undefined) {
    const missing = (value: T): RuntimeDescendantResult<T> => ({ value, telemetry: "missing" });
    return types.isPromise(value) ? value.then(missing) : missing(value);
  }
  const { directory } = context;
  const complete = (value: T): RuntimeDescendantResult<T> => ({ value, telemetry: journal.drain(true) });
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
        journal.drain();
      } catch (error) {
        reject(error);
        controller.abort(error);
      }
    }, 25).unref());
  });
  return Promise.race([value, cutoff]).then(complete, failure).finally(() => {
    clearInterval(watcher);
    remove(directory);
  });
}

function isDescendantCutoff(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  if ("status" in error) return error.status === DESCENDANT_CALL_CUT_EXIT_CODE;
  return "code" in error && error.code === DESCENDANT_CALL_CUT_EXIT_CODE;
}

function publish(directory: string, name: string, record: unknown): void {
  withoutNodeInputTracking(() => {
    const temporary = join(directory, `snapshot-${randomUUID()}.tmp`);
    try {
      writeFileSync(temporary, JSON.stringify(record), { flag: "wx", encoding: "utf8" });
      linkSync(temporary, join(directory, name));
    } finally {
      remove(temporary);
    }
  });
}

function validObservationRoute(key: unknown): key is ObservationRoute {
  if (typeof key !== "object" || key === null || Object.keys(key).length !== 3 ||
    !("law" in key) || typeof key.law !== "string" || key.law.trim() === "" ||
    !("test" in key) || typeof key.test !== "string" || key.test.trim() === "" ||
    !("route" in key) || typeof key.route !== "object" || key.route === null ||
    Object.keys(key.route).length !== 2 || !("kind" in key.route)) return false;
  const route = key.route;
  switch (route.kind) {
    case "constructed": return "name" in route && typeof route.name === "string" && route.name.trim() !== "";
    case "fixed_history": return "id" in route && typeof route.id === "string" && route.id.trim() !== "";
    case "fixed_seed": return "seed" in route && typeof route.seed === "number" && route.seed >= 0 &&
      Number.isSafeInteger(route.seed);
    case "enumerated_case": return "index" in route && typeof route.index === "number" && route.index >= 0 &&
      Number.isSafeInteger(route.index);
    default: return false;
  }
}

export function readDescendantContext(environment = process.env): DescendantContext | undefined {
  const source = environment[contextVariable];
  if (source === undefined) return undefined;
  try {
    const context = JSON.parse(source) as Partial<DescendantContext> | null;
    if (typeof context?.directory !== "string" || typeof context.owner?.token !== "string" ||
      dirname(resolve(context.directory)) !== resolve(tmpdir()) ||
      !basename(context.directory).startsWith(directoryPrefix)) return undefined;
    const { owner, directory } = context;
    if ((owner.active !== null && (typeof owner.active !== "string" || owner.active === "" ||
      owner.active.trim() !== owner.active || /\p{Cc}/u.test(owner.active))) ||
      !validObservationRoute(owner.key)) return undefined;
    if (owner.limit !== undefined &&
      (!Number.isSafeInteger(owner.limit) || !Number.isSafeInteger(owner.limit + 1) ||
        owner.limit < 0 || typeof owner.active !== "string")) return undefined;
    return { directory, owner };
  } catch {
    return undefined;
  }
}

export function writeDescendantCounts(
  snapshot: () => string,
  final: boolean,
  context = readDescendantContext(),
  termination?: DescendantTermination,
): boolean {
  if (context === undefined) return false;
  try {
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
    const record: JournalRecord = { owner, counts, producer, sequence: writer.sequence, ...termination };
    publish(directory, final ? receiptName : checkpointName(writer.sequence), record);
    if (final) writers.delete(directory);
    else writer.sequence++;
    return true;
  } catch {
    return false;
  }
}
