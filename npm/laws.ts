import { AsyncLocalStorage } from "node:async_hooks";
import { appendFileSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { getCallSites, inspect, isDeepStrictEqual, types } from "node:util";
import { OracleClockLimitError } from "../ts/clock.ts";
import { createHash } from "node:crypto";
import { encodeOracleComparison, encodeOracleData, OracleDataError, observationKey, validateObservation } from "../ts/data.ts";
import { createProbes, type ProbeControl } from "../ts/probe.ts";
import type { Step } from "./node.ts";
import { loadTenkei } from "./node-loader.ts";
import { checkRepeat, hasSharedReferenceOrAccessor, lawEvidence, logEvidence, projectPath, saveCase, visit, type Regression } from "./law-evidence.ts";
import { withLawWork } from "./gap-work.ts";
import { oracleRoute } from "./route.ts";
import { assertRegisteredOracleProperty, oraclePropertyOptions, oracleReplaySkips, prefix, recordOracleFiniteReplay, runConfig } from "./law-config.ts";
import { OracleCheckpointFailure, OracleModelError, OracleViolation } from "./law-errors.ts";
import { examples, validateCampaign, type CalibrationHistory, type Example, type ProbeHistories, type Source } from "./law-histories.ts";

export { OracleDataError };
export * from "./law-arbitrary.ts";
export * from "./law-errors.ts";
export { configureOracles, validateOraclePropertyRegistry, assertRegisteredOracleProperty, readOracleRunConfig,
  oracleRandomParameters, withOracleFixedHistories, oracleReplayRequested, oracleReplaySkips, oracleReplayTest,
  oracleCalibrationTest, oracleRuns, oraclePropertyOptions, recordOracleReplay, recordOracleFiniteReplay,
  oracleReplayReporter, type OracleConfigurationOptions, type OracleReplayConfig, type OracleReplayWitness } from "./law-config.ts";
export type { DeclaredState, ReadonlyHistory, ConstructedHistory, FixedHistory, GeneratedHistories,
  EnumeratedHistories, CalibrationHistory, ProbeHistories } from "./law-histories.ts";

const wasm = await loadTenkei();

function readCase(path: string): Regression {
  return JSON.parse(wasm.parseRegressionCase(readFileSync(path, "utf8")));
}

export type OracleLaw = {
  statement: string; authority: string; limits: string;
  invariants?: readonly string[];
  modelCheck?: { step: string; maxSteps: number };
};
export type Observation = { checkpoint: string; value: unknown };

type RecordBrands = { previous?: { source: unknown; records?: ReadonlyMap<object, unknown> | object[] } };

function plainRecord(value: object, known: boolean): value is Record<string, unknown> {
  if (types.isProxy(value) || Object.getPrototypeOf(value) !== Object.prototype) return false;
  if (known) return Object.getOwnPropertySymbols(value).length === 0;
  return !Array.isArray(value) && !types.isMap(value) && !types.isSet(value) && !types.isDate(value) &&
    !types.isRegExp(value) && !types.isNativeError(value) && !types.isAnyArrayBuffer(value) &&
    !types.isArrayBufferView(value) && !types.isBoxedPrimitive(value) && !types.isPromise(value) &&
    !types.isWeakMap(value) && !types.isWeakSet(value) && !types.isMapIterator(value) &&
    !types.isSetIterator(value) && !types.isGeneratorObject(value) && !types.isArgumentsObject(value) &&
    Object.getOwnPropertySymbols(value).length === 0;
}

function dataField(value: object, key: string | number) {
  const field = Object.getOwnPropertyDescriptor(value, key);
  return field?.enumerable && Object.hasOwn(field, "value") &&
    typeof field.value !== "symbol" && typeof field.value !== "function";
}

type Snapshot<P> = { history: P; copy: () => P };

function primitiveSnapshot<P extends unknown[]>(source: P): Snapshot<P> {
  const history = structuredClone(source);
  const keys = Object.keys(history);
  const dense = keys.length === history.length && (!history.length || keys.at(-1) === String(history.length - 1));
  if (dense && history.every(value => value === null || typeof value !== "object")) {
    return { history, copy: () => history.slice() as P };
  }
  return { history, copy: () => structuredClone(history) };
}

const lookupGetter: unknown = Object.getOwnPropertyDescriptor(Object.prototype, "__lookupGetter__")?.value;

function hasOwnFieldWithoutGetter(record: Record<string, unknown>, key: string): boolean {
  return typeof lookupGetter === "function"
    ? Object.hasOwn(record, key) && !lookupGetter.call(record, key)
    : !!dataField(record, key);
}

function copyRecord(row: Record<string, unknown>, keys: string | string[] | undefined) {
  const copy = { ...row };
  if (typeof keys === "string") copy[keys] = { ...row[keys] as object };
  else if (keys) for (const key of keys) copy[key] = { ...row[key] as object };
  return copy;
}

function historyCopier<P>(source: P, brands: RecordBrands): Snapshot<P> | undefined {
  const repeated = brands.previous?.source === source;
  const records = repeated ? brands.previous?.records : undefined;
  let order = Array.isArray(records) ? records : undefined;
  const known = Array.isArray(records) ? undefined : records;
  let cursor = 0;
  const directSearchLimit = 16;
  let replacements = 0;
  let identities: Set<object> | undefined;
  brands.previous = undefined;
  function replaceAt(order: object[], index: number, value: object) {
    if (++replacements <= directSearchLimit) {
      const position = order.indexOf(value);
      if (position !== -1) {
        if (position < index) return false;
        order[position] = order[index];
      }
    } else {
      identities ??= new Set(order);
      if (identities.has(value)) return false;
      identities.delete(order[index]);
      identities.add(value);
    }
    order[index] = value;
    return true;
  }
  if (types.isProxy(source) || !Array.isArray(source) || Object.getPrototypeOf(source) !== Array.prototype) return;
  if (source.length && !dataField(source, 0)) return;
  if (!source.length || source[0] === null || typeof source[0] !== "object") return primitiveSnapshot(source);
  const arrayKeys = Object.keys(source);
  if (arrayKeys.length !== source.length || arrayKeys.at(-1) !== String(source.length - 1)) return;
  type Origin = number | { owner: number; key: string };
  let firstIndex = order ? undefined : new Map<object, Origin>();
  const children: (string | string[] | undefined)[] = [];
  function indexPrefix(order: object[], current: number, partial?: string | string[]) {
    const index = new Map<object, Origin>();
    let position = 0;
    for (let owner = 0; position < cursor; owner++) {
      index.set(order[position++], owner);
      const fields = owner === current ? partial : children[owner];
      if (fields === undefined) continue;
      index.set(order[position++], -owner - 1);
      if (typeof fields !== "string") {
        for (let j = 1; j < fields.length; j++) index.set(order[position++], { owner, key: fields[j] });
      }
    }
    return index;
  }
  function copyRow(row: Record<string, unknown>, index: number) {
    return copyRecord(row, children[index]);
  }
  const links: { row: number; key: string; owner: number; original: string }[] = [];
  let aliases: Uint32Array | undefined;
  const plan = new Array(source.length);
  for (let i = 0; i < source.length; i++) {
    if (i !== 0 && (typeof lookupGetter === "function" ? lookupGetter.call(source, i) : !dataField(source, i))) return;
    const row = source[i];
    if (row === null || typeof row !== "object") return;
    let first: Origin | undefined;
    let rowMatched = false;
    if (order) {
      if (cursor >= order.length) return historyCopier(source, brands);
      rowMatched = order[cursor] === row;
      if (!rowMatched && !replaceAt(order, cursor, row)) {
        if (i + 1 === source.length && !children.length && cursor + 1 === order.length && replacements <= directSearchLimit) {
          first = order.indexOf(row);
        } else firstIndex = indexPrefix(order, i);
        order = undefined;
      } else cursor++;
    }
    first ??= firstIndex?.get(row);
    if (first !== undefined) {
      if (typeof first !== "number" || first < 0) return;
      aliases ??= new Uint32Array(source.length);
      aliases[i] = first + 1;
      plan[i] = plan[first];
      continue;
    }
    if (!plainRecord(row, rowMatched || !!known?.has(row))) return;
    firstIndex?.set(row, i);
    let keys: string | string[] | undefined;
    for (const key in row) {
      if (!hasOwnFieldWithoutGetter(row, key)) return;
      const child = row[key];
      if (typeof child === "symbol" || typeof child === "function") return;
      if (child === null || typeof child !== "object") continue;
      let childMatched = false;
      if (order) {
        if (cursor >= order.length) return historyCopier(source, brands);
        childMatched = order[cursor] === child;
        if (!childMatched && !replaceAt(order, cursor, child)) {
          firstIndex = indexPrefix(order, i, keys);
          order = undefined;
        } else cursor++;
      }
      const origin = firstIndex?.get(child);
      if (origin !== undefined) {
        if (typeof origin === "number") {
          if (origin >= 0) return;
          const owner = -origin - 1;
          const fields = owner === i ? keys : children[owner];
          if (fields === undefined) return;
          links.push({ row: i, key, owner, original: typeof fields === "string" ? fields : fields[0] });
        } else {
          links.push({ row: i, key, owner: origin.owner, original: origin.key });
        }
        continue;
      }
      if (!plainRecord(child, childMatched || !!known?.has(child))) return;
      for (const field in child) {
        if (!hasOwnFieldWithoutGetter(child, field)) return;
        const value = child[field];
        if (typeof value === "symbol" || typeof value === "function" || (value !== null && typeof value === "object")) return;
      }
      firstIndex?.set(child, keys === undefined ? -i - 1 : { owner: i, key });
      if (keys === undefined) keys = key;
      else if (typeof keys === "string") keys = [keys, key];
      else keys.push(key);
    }
    if (keys === undefined) plan[i] = { ...row };
    else {
      children[i] = keys;
      plan[i] = copyRecord(row, keys);
    }
  }
  if (order && cursor !== order.length) return historyCopier(source, brands);
  if (!repeated) brands.previous = { source };
  else if (order) brands.previous = { source, records: order };
  else if (Array.isArray(records) && records.length - cursor <= directSearchLimit) {
    for (let i = cursor; i < records.length; i++) records[i] = {};
    brands.previous = { source, records };
  } else if (firstIndex) {
    brands.previous = { source, records: aliases || links.length ? firstIndex : Array.from(firstIndex.keys()) };
  }
  const history = plan as P;
  if (!aliases && !links.length) {
    if (children.length) return { history, copy: () => plan.map(copyRow) as P };
    return { history, copy: () => plan.map(row => ({ ...row })) as P };
  }
  function connect(rows: Record<string, unknown>[]) {
    for (const { row, key, owner, original } of links) rows[row][key] = rows[owner][original];
  }
  if (links.length) connect(plan);
  if (!aliases) return { history, copy: () => {
    const copy = plan.map(copyRow);
    connect(copy);
    return copy as P;
  } };
  const indices = aliases;
  const copyRows = () => {
    const copy = new Array(plan.length);
    for (let i = 0; i < plan.length; i++) {
      const first = indices[i];
      if (first) copy[i] = copy[first - 1];
      else copy[i] = children.length ? copyRow(plan[i], i) : { ...plan[i] };
    }
    if (links.length) connect(copy);
    return copy as P;
  };
  return { history, copy: copyRows };
}

// structuredClone drops Error subclasses and custom fields from both
// enumerated histories and observations, which can change a verdict.
function copyOracleData<T>(input: T): T {
  const seen = new Map<object, object>();
  function copy(value: unknown): unknown {
    if (!value || typeof value !== "object") return value;
    if (seen.has(value)) return seen.get(value);
    if (types.isMap(value)) {
      const result = new Map();
      seen.set(value, result);
      for (const [key, item] of value) result.set(copy(key), copy(item));
      return result;
    }
    if (types.isSet(value)) {
      const result = new Set();
      seen.set(value, result);
      for (const item of value) result.add(copy(item));
      return result;
    }
    const error = types.isNativeError(value);
    const result = Array.isArray(value) ? [] : error
      ? Object.setPrototypeOf(new Error(), Object.getPrototypeOf(value))
      : Object.create(Object.getPrototypeOf(value));
    seen.set(value, result);
    for (const key of Object.getOwnPropertyNames(value)) {
      if ((error && key === "stack") || (Array.isArray(value) && key === "length")) continue;
      const field = Object.getOwnPropertyDescriptor(value, key)!;
      Object.defineProperty(result, key, {
        value: copy(field.value), enumerable: field.enumerable, writable: true, configurable: true,
      });
    }
    return result;
  }
  return copy(input) as T;
}

function failureText(cause: unknown) {
  if (types.isNativeError(cause) || cause instanceof DOMException) return cause.message;
  return inspect(cause, { customInspect: false, depth: 2 });
}

function copyTrace(trace: readonly Observation[]): readonly Observation[] {
  if (trace.length === 1) {
    const { checkpoint, value } = trace[0];
    if (typeof checkpoint === "string" && (value === null || typeof value !== "object")) {
      return [{ checkpoint, value }];
    }
  }
  return copyOracleData(trace);
}

type Difference = {
  kind: "violation"; checkpoint: string; difference: string; law?: string;
  values?: { actual: unknown; expected: unknown }; cause?: unknown;
};
export type Verdict = { kind: "pass" } | Difference;
export const pass = Object.freeze({ kind: "pass" } as const);

export function violation(checkpoint: string, difference: string, law?: string, values?: Difference["values"]): Difference {
  return { kind: "violation", checkpoint, difference, law, values };
}

export function differs(checkpoint: string, law: string, actual: unknown, expected: unknown, difference = "values differ") {
  if (Object.is(actual, expected) && typeof law === "string" && /^[A-Za-z0-9_.-]+$/.test(law)) {
    if (actual === null || actual === undefined) return;
    switch (typeof actual) {
      case "string":
      case "number":
      case "boolean":
      case "bigint":
        return;
    }
  }
  const result = wasm.compareObservations(JSON.stringify({
    law, expected: [encodeOracleComparison(expected)], actual: [encodeOracleComparison(actual)],
  }));
  if (JSON.parse(result) !== null) return violation(checkpoint, difference, law, { actual, expected });
}

type Driver<P> = (plan: P, observe: (checkpoint: string, value: unknown) => void) => void | Promise<void>;
export type Calibration<H, P> = {
  name: string; law: string; difference?: string | RegExp; history?: CalibrationHistory;
} & ({ corrupt: (trace: readonly Observation[], plan: P) => readonly Observation[] | undefined } | { driver: Driver<P> });

export type OraclePropertyOptions<H, E, P = H> = {
  id: string;
  law: OracleLaw;
  histories: readonly H[] | Source<H>;
  label?: (history: H) => string;
  resolve?: (history: H) => P;
  model: (plan: P, trace: readonly Observation[]) => E;
  driver: Driver<P>;
  /** Await a per-history completion signal after a successful driver, before judging its observations. */
  observeUntil?: (plan: P) => Promise<void>;
  check: (plan: P, observations: readonly Observation[], expected: E) => Verdict;
  reached?: (plan: P, trace: readonly Observation[], expected: E) => Iterable<string>;
  predict?: (plan: P) => Readonly<Record<string, boolean>>;
  probeHistories?: Readonly<Record<string, ProbeHistories>>;
  calibrations?: readonly Calibration<H, P>[];
  owns?: readonly string[];
  quintSteps?: (history: H) => Step[];
  repeatFirst?: number;
  timeout?: number;
  work?: { ratio: number };
};

declare global {
  /** `oracle-gaps` records here what each law reaches. */
  var __tenkeiLaw: (<T>(id: string, run: () => T) => T) | undefined;
  var __oracleProbe: ((name: string, condition: unknown) => void) | undefined;
  var __oracleObserve: ((checkpoint: string, value: unknown) => void) | undefined;
  var __oracleVerdict: ((verdict: { property: string; law: string; checkpoint: string }) => void) | undefined;
  var __oracleWorkBound: ((ratio: number) => void) | undefined;
}

type Register = (name: string, body: () => Promise<void>, timeout: number) => unknown;
type ReachEntries = Map<number, ReadonlySet<string>>;
type ForcedProbe = { name: string; state: string; probe: string; entered: boolean };
type ProbeWindow = {
  calls: Map<string, boolean>;
  closed: boolean;
  trace: Observation[];
  spin?: { at: number; maxTimers: number };
};
const probeWindows = new AsyncLocalStorage<ProbeWindow>();
export function recordClockLimit(maxTimers: number) {
  const window = probeWindows.getStore();
  if (!window || window.closed) return false;
  window.spin ??= { at: window.trace.length, maxTimers };
  return true;
}

function recordProbe(name: string, condition: unknown) {
  const window = probeWindows.getStore();
  if (!window) return;
  if (window.closed) {
    throw new Error("probe " + name + " was called after its history ended. The driver must await the work it starts, so every probe call belongs to one history.");
  }
  window.calls.set(name, Boolean(condition) || window.calls.get(name) === true);
}

type CampaignTest = {
  signal: AbortSignal;
  shrinkUntil: number;
  stringify: (value: unknown) => string;
  campaignSeed: (runs: number) => number;
  select?: { kind: "fixed"; seed: number; name: string }
    | { kind: "case"; index: number; entries: ReachEntries } | { kind: "reach"; entries: ReachEntries }
    | ({ kind: "calibration"; history?: CalibrationHistory; label?: string } & ({ index: number } | { forced: ForcedProbe }))
    | { kind: "random"; name: string } | { kind: "history"; name: string }
    | { kind: "determinism"; name?: string; index?: number; fixed?: string };
  command: (variables?: Record<string, string>) => string;
};
type CampaignRunner = {
  file?: string;
  register(file: string, timeout: number, run: (test: CampaignTest) => Promise<void>): void;
};

let register: Register = (name, body, timeout) => test(name, { timeout }, body);
export function setOracleTest(runner: Register) {
  register = runner;
}

function matches(ref: CalibrationHistory | undefined, example: Example<unknown>, label?: string) {
  if (!ref) return true;
  if (!example.ref) return false;
  return "enumerated" in ref && typeof ref.enumerated === "string"
    ? "enumerated" in example.ref && ref.enumerated === label
    : isDeepStrictEqual(ref, example.ref);
}

function shellValue(value: string) {
  return /^[\w.:-]+$/.test(value) ? value : "'" + value.replaceAll("'", "'\\''") + "'";
}

const entryFiles = new Set([import.meta.url, new URL("./vitest.js", import.meta.url).href]
  .flatMap(url => [url, fileURLToPath(url)]));

function sourceFile() {
  const caller = getCallSites().find(({ scriptName }) => scriptName && !entryFiles.has(scriptName) && !scriptName.startsWith("node:"));
  if (!caller) throw new Error("Unable to identify the oracle test file");
  return caller.scriptName.startsWith("file:") ? fileURLToPath(caller.scriptName) : caller.scriptName;
}

type Evidence = { nextPath?: string; replayRuns?: number; caseChecked?: boolean; seed: number; path: string; unit?: string; law?: string; checkpoint?: string; difference?: string; random?: true };
type Event = (kind: "registered" | "failed" | "passed" | "replay", evidence?: Evidence) => void;

const registrations = new Map<string, Set<string>>();
export function oracleProperty<const H, E, P = H>(options: OraclePropertyOptions<H, E, P>, registerTest: Register | CampaignRunner = register) {
  const { id, owns = [], work, law, histories } = options;
  if (options.repeatFirst !== undefined && (!Number.isSafeInteger(options.repeatFirst) || options.repeatFirst < 1)) {
    throw new Error(id + " repeatFirst must be a positive safe integer");
  }
  assertRegisteredOracleProperty(id);
  const file = typeof registerTest === "function" ? sourceFile() : registerTest.file ?? sourceFile();
  const ids = registrations.get(file) ?? new Set<string>();
  if (ids.has(id)) throw new Error("oracleProperty " + id + ": another oracleProperty in this file has this id (" + file + ")");
  ids.add(id);
  registrations.set(file, ids);
  if (![law.statement, law.authority, law.limits].every(value => value?.trim())) {
    throw new Error(id + " requires a statement, authority and limits");
  }
  if (options.owns !== undefined && (!Array.isArray(owns) || !owns.length || !owns.every(item => typeof item === "string"))) {
    throw new Error(id + ": `owns` must be a non-empty literal list of strings");
  }
  if (work !== undefined && (!Number.isFinite(work?.ratio) || work.ratio < 1)) {
    throw new Error(id + ": `work.ratio` must be a finite number of at least 1");
  }
  if (options.predict !== undefined && !("arbitrary" in histories)) {
    throw new Error(id + ": `predict` needs probe-bound states, which only a generated source declares.");
  }
  if (law.modelCheck && (!law.authority.endsWith(".qnt") || !law.invariants?.length ||
      !Number.isSafeInteger(law.modelCheck.maxSteps) || law.modelCheck.maxSteps < 0 || !law.modelCheck.step)) {
    throw new Error(id + " requires a Quint authority, invariant, step and nonnegative bound");
  }
  const source: Source<H> = "enumerated" in histories || "arbitrary" in histories ? histories : { enumerated: histories };
  validateCampaign(id, source);
  const manifest = process.env.ORACLE_MANIFEST;
  if (manifest) {
    const budget = "enumerated" in source ? source.enumerated.length : { runs: source.runs };
    appendFileSync(manifest, JSON.stringify({ id, file, authority: law.authority, histories: budget }) + "\n");
  }
  const channel = process.env.TENKEI_ORACLE_EVENTS;
  const event: Event = (kind, evidence) => {
    if (channel) appendFileSync(channel, JSON.stringify({ id, file, owns, kind, work, ...evidence }) + "\n");
  };
  event("registered");
  const input = process.env.TENKEI_REGRESSION;
  const saved = input ? readCase(input) : undefined;
  if (saved && (id !== saved.property || saved.file !== projectPath(file))) return;
  logEvidence({ kind: "registered", id, file: projectPath(file) });
  if (typeof registerTest !== "function" || !oracleReplaySkips(id)) {
    const timeout = channel && process.env.TENKEI_ORACLE_TEST_TIMEOUT
      ? Number(process.env.TENKEI_ORACLE_TEST_TIMEOUT) : options.timeout ?? 120_000;
    const run = (test?: CampaignTest) => {
      const judge = () => campaign(options, source, event, file, saved, test);
      return globalThis.__tenkeiLaw ? globalThis.__tenkeiLaw(id, judge) : judge();
    };
    if (typeof registerTest === "function") {
      registerTest(id, () => run(), timeout);
    } else {
      globalThis.__oracleProbe = recordProbe;
      registerTest.register(file, timeout, run);
    }
  }
}

async function campaign<H, E, P>(options: OraclePropertyOptions<H, E, P>, source: Source<H>, event: Event, file: string, saved?: Regression, test?: CampaignTest) {
  const { id, work } = options;
  const select = test?.select;
  const forced = select?.kind === "calibration" && "forced" in select ? select.forced : undefined;
  const fault: Calibration<H, P> | undefined = select?.kind !== "calibration" ? undefined
    : "index" in select ? { ...options.calibrations![select.index], history: select.history }
    : { name: select.forced.name, law: "reach agreement", history: select.history, driver: options.driver };
  const config = runConfig();
  const replay = config.selection.kind === "replay";
  const calibrations = fault ? [fault] : !select || replay ? options.calibrations ?? [] : [];
  const ref = fault?.history;
  const judgePrefix = select !== undefined;
  const limit = process.env.TENKEI_REPLAY_SIBLINGS;
  const siblings = limit === undefined ? 0 : Number(limit);
  if (limit !== undefined) {
    if (!/^[1-9]\d*$/.test(limit) || !Number.isSafeInteger(siblings)) {
      throw new OracleModelError("TENKEI_REPLAY_SIBLINGS must be a positive safe integer");
    }
    if (!replay || saved || config.calibration !== null || process.env.TENKEI_EXPECT_CASE !== undefined) {
      throw new OracleModelError("Sibling exploration requires a replay without calibration or a saved case");
    }
  }
  let replayRuns = 0;
  function recordReplayResult(failed: boolean) {
    if (config.selection.kind === "replay") {
      recordOracleFiniteReplay(id, { seed, path: config.selection.path, numRuns: replayRuns, failed, file });
    }
  }
  const expectedPath = process.env.TENKEI_EXPECT_CASE;
  const expectedCase = expectedPath === undefined ? undefined : readCase(expectedPath);
  if (expectedCase) {
    if (!replay || saved) throw new OracleModelError("TENKEI_EXPECT_CASE requires a seed and path replay");
    if (expectedCase.property !== id || expectedCase.file !== projectPath(file)) {
      throw new OracleModelError(`Replay target mismatch for ${id} in ${projectPath(file)}`);
    }
  }
  let seed = config.selection.seed ?? 0;
  if ("arbitrary" in source) {
    if (select?.kind === "fixed") {
      const construction = source.constructed?.find(c => c.name === select.name);
      seed = construction && (construction.drawnBases ?? source.drawnBases)
        ? test!.campaignSeed(source.runs) : select.seed;
    } else if (fault || select?.kind === "determinism" || select?.kind === "history") seed = source.fixedSeeds?.[0] ?? 0;
    else seed = test ? test.campaignSeed(source.runs) : oraclePropertyOptions(source.runs, id).seed;
  }
  if (fault?.history && "constructed" in fault.history && "arbitrary" in source) {
    const name = fault.history.constructed;
    source = { ...source, constructed: source.constructed?.filter(c => c.name === name) };
    seed = 2166136261;
    for (const char of id + "\0" + fault.name) seed = Math.imul(seed ^ char.codePointAt(0)!, 16777619);
  }
  const states = [...source.states ?? [], ...source.measured ?? []];
  const names = states.map(state => typeof state === "string" ? state : state.name);
  const probes = states.filter(state => typeof state !== "string");
  const required = source.states?.length ?? 0;
  using coverage = new wasm.LawCoverage(names.slice(0, required), names.slice(required), calibrations.map(f => f.name));
  const checkedProbes = new Set<string>();
  for (const name of Object.keys(options.probeHistories ?? {})) {
    if (!probes.some(state => state.name === name)) throw new OracleModelError("Unknown probe state " + name);
  }
  if (work && !fault && select?.kind !== "determinism" && select?.kind !== "reach") {
    globalThis.__oracleWorkBound?.(work.ratio);
  }

  const brands: RecordBrands = {};
  type Recorded = { plan: P; observations: readonly Observation[]; calls: Map<string, boolean> };
  async function evaluate(example: Example<H>, calibration?: Calibration<H, P>, control?: ProbeControl, previousRun?: Recorded) {
    // A corruption reuses the trace. A determinism check reuses only the plan.
    const clean = calibration ? previousRun : undefined;
    const input = example.history;
    // A resolver needs the authored key. Cloning enumerated data loses Error subclasses and fields.
    const prototype = test && input !== null && typeof input === "object" ? Object.getPrototypeOf(input) : null;
    const instance = prototype && prototype !== Object.prototype && prototype !== Array.prototype;
    let plan: P;
    let planForCall: () => P;
    if (test && "enumerated" in source && !options.resolve && !ref) {
      plan = input as unknown as P;
      planForCall = () => copyOracleData(plan);
    } else if (select?.kind === "determinism" || ref || (test && options.resolve) || instance) {
      plan = previousRun ? previousRun.plan : options.resolve ? options.resolve(input) : input as unknown as P;
      planForCall = () => plan;
    } else {
      const prepared = options.resolve ? undefined : historyCopier(input, brands);
      const history = prepared ? prepared.history : structuredClone(input);
      plan = options.resolve ? options.resolve(history) : history as unknown as P;
      planForCall = prepared ? () => prepared.copy() as unknown as P : () => structuredClone(plan);
    }
    const driver = calibration && "driver" in calibration ? calibration.driver : options.driver;
    const trace: Observation[] = clean ? [...clean.observations] : [];
    const window: ProbeWindow = { calls: clean?.calls ?? new Map(), closed: false, trace };
    const recorder = select ? undefined : createProbes(wasm, control);
    const previous = globalThis.__oracleProbe;
    let rejected: OracleDataError | undefined;
    const record = (checkpoint: string, value: unknown) => {
      if (select?.kind === "determinism") {
        trace.push({ checkpoint, value: observationKey(value, trace.length, checkpoint) });
      } else {
        if (test) validateObservation(value, trace.length, checkpoint);
        else encodeOracleData(value);
        trace.push({ checkpoint, value: value !== null && typeof value === "object" ? copyOracleData(value) : value });
      }
      globalThis.__oracleObserve?.(checkpoint, value);
    };
    const observe = (checkpoint: string, value: unknown) => {
      if (rejected) throw rejected;
      try {
        record(checkpoint, value);
      } catch (cause) {
        if (test && cause instanceof OracleDataError) rejected = cause;
        throw cause;
      }
    };
    let phase = calibration ? "mutant run" : "clean run";
    try {
      if (recorder) globalThis.__oracleProbe = (name, condition) => recorder.record(name, Boolean(condition));
      let driverFailure: Difference | undefined;
      try {
        if (!clean) {
          const driverPlan = planForCall();
          if (select) await probeWindows.run(window, driver, driverPlan, observe);
          else await driver(driverPlan, observe);
          if (options.observeUntil) {
            if (select) await probeWindows.run(window, options.observeUntil, driverPlan);
            else await options.observeUntil(driverPlan);
          }
        }
        if (forced && calibration) window.calls.set(forced.probe, forced.entered);
      } catch (cause) {
        if (rejected) throw rejected;
        if (fault && !calibration && !window.spin) {
          if (!ref) return;
          throw cause;
        }
        if (select?.kind === "determinism" || cause instanceof OracleDataError || cause instanceof OracleModelError) throw cause;
        const { law, checkpoint } = cause instanceof OracleClockLimitError || cause instanceof OracleCheckpointFailure
          ? cause : { law: id, checkpoint: "driver" };
        driverFailure = { kind: "violation", checkpoint, difference: failureText(cause), law, cause };
      } finally {
        window.closed = true;
        if (recorder) {
          if (previous) globalThis.__oracleProbe = previous;
          else delete globalThis.__oracleProbe;
        }
      }
      if (rejected) throw rejected;
      // Vitest repeats the driver independently of the model and check.
      if (select?.kind === "determinism") {
        if (window.spin) trace.push({ checkpoint: "clock", value: window.spin.at });
        return { observations: trace, reached: new Set<string>(), plan, expected: undefined, failure: undefined, calls: window.calls };
      }
      const spin = window.spin;
      const cut = spin && (spin.at < trace.length || !!driverFailure);
      if (spin) trace.length = spin.at;
      let observations: readonly Observation[] = trace;
      if (calibration && "corrupt" in calibration) {
        phase = "corruption";
        const changed = calibration.corrupt(copyTrace(trace), planForCall());
        if (!changed) return;
        observations = changed;
        phase = "mutant judgment";
      }
      let expected: E;
      let verdict: Verdict;
      try {
        expected = options.model(planForCall(), copyTrace(trace));
      } catch (cause) {
        if (select && !driverFailure && !cut) throw cause;
        const reason = driverFailure ? " Driver error: " + failureText(driverFailure.cause) : "";
        const error = new OracleModelError(id + " model failed: " + failureText(cause) + reason, { cause });
        if (driverFailure) error.driverError = driverFailure.cause;
        throw error;
      }
      try {
        verdict = driverFailure && !judgePrefix ? driverFailure : options.check(planForCall(), copyTrace(observations), expected);
      } catch (cause) {
        if (!select) throw new OracleModelError(id + " model or check failed: " + String(cause), { cause });
        if (!cut) throw driverFailure ? driverFailure.cause : cause;
        verdict = pass;
      }
      const checkpoint = verdict?.kind === "violation" ? verdict.checkpoint : undefined;
      if (spin && !trace.some(o => o.checkpoint === checkpoint)) {
        verdict = violation("clock", new OracleClockLimitError(spin.maxTimers).message, "bounded clock");
      }
      if (spin && driverFailure && verdict.kind === "violation") {
        verdict = { ...verdict, cause: driverFailure.cause };
      } else if (judgePrefix && driverFailure) {
        if (verdict?.kind !== "violation") throw driverFailure.cause;
        const { checkpoint } = verdict;
        if (!trace.some(o => o.checkpoint === checkpoint)) throw driverFailure.cause;
        verdict = { ...verdict, cause: driverFailure.cause };
      }
      if (verdict?.kind !== "pass" && verdict?.kind !== "violation") throw new OracleModelError(id + " returned an invalid verdict");
      const reached = new Set(options.reached?.(plan, observations, expected) ??
        observations.filter(o => o.checkpoint === "reach").map(o => String(o.value)));
      let failure = verdict.kind === "violation" ? verdict : undefined;
      if (select && probes.length) {
        const predicted = options.predict!(plan);
        for (const { name, probe } of probes) {
          const expectedEntry = predicted[name] === true;
          const entered = window.calls.get(probe) === true;
          if (expectedEntry && entered) reached.add(name);
          else reached.delete(name);
          if (failure || expectedEntry === entered) continue;
          const reason = window.calls.has(probe) ? "was reached with a false condition" : "was never reached";
          failure = violation("states", expectedEntry
            ? 'the model predicts that this history enters "' + name + '", but probe ' + probe + " " + reason
            : 'probe ' + probe + ' was entered, but the model predicts that this history does not enter "' + name + '"',
          "reach agreement");
        }
      } else if (recorder && probes.length && !failure) {
        const predicted = options.predict?.(plan);
        if (!predicted) throw new OracleModelError(id + " requires probe predictions");
        const entries: Record<string, boolean> = Object.create(null);
        for (const { name, probe } of probes) {
          if (typeof predicted[name] !== "boolean") throw new OracleModelError("Missing prediction for " + name);
          entries[probe] = predicted[name];
          if (recorder.count(probe)?.entries) reached.add(name);
          else reached.delete(name);
        }
        const mismatch = recorder.compare(entries);
        if (mismatch) failure = violation("states", JSON.stringify(mismatch), "reach agreement");
      }
      return { failure, observations, reached, plan, expected, calls: window.calls };
    } catch (cause) {
      if (fault && !ref && !calibration) return;
      if (!ref || !fault || select?.kind !== "calibration") throw cause;
      const selected = "fixed" in ref ? "fixed history: " + ref.fixed
        : "constructed" in ref ? "constructed history: " + ref.constructed + " (seed " + seed + ")"
        : "enumerated history: " + (select.label ?? ref.enumerated);
      const reason = failureText(cause);
      throw new Error(id + ': calibration "' + fault.name + '" on ' + selected +
        ": selected " + phase + " failed: " + reason, { cause });
    } finally {
      recorder?.free();
    }
  }

  type Result = NonNullable<Awaited<ReturnType<typeof evaluate>>>;
  function replayCommand({ seed, path, unit, route }: Example<H>, calibration?: string) {
    const env = prefix();
    if (test && (fault || (route !== "random seed" && select?.kind !== "fixed" && !replay))) return test.command();
    const variables: Record<string, string> = {
      [env + "_PROPERTY"]: id, [env + "_SEED"]: String(seed), [env + "_PATH"]: path,
    };
    if (unit) variables[env + "_UNIT"] = unit;
    if (config.multiplier !== 1) variables[env + "_RUNS_MULTIPLIER"] = String(config.multiplier);
    if (calibration) variables[env + "_CALIBRATION"] = calibration;
    if (test) return test.command(variables);
    return "Replay: " + Object.entries(variables).map(([key, value]) => key + "=" + shellValue(value)).join(" ");
  }

  function drawnGuidance(example: Example<H>): string[] {
    if (select?.kind !== "fixed" || example.route !== "random seed") return [];
    const index = example.path.split(":")[0];
    return [
      `Drawn base: example ${index} is base ${index} of constructed history "${select.name}" drawn from the run's random seed ${example.seed}. ` +
      "Use the printed seed to replay this history on the base commit. If it fails there too, file it with its full history, or find its issue, and do not block on it.",
    ];
  }

  async function fail(example: Example<H>, initial: Difference): Promise<never> {
    let current = example;
    let failure = initial;
    let attempts = 0;
    const different = new Set<string>();
    // One failing history detects a mutant. Do not search for a smaller one.
    // TanStack Oracles' gap check sets the global instead of the variable.
    const first = process.env.TENKEI_PATCH || (globalThis as { __oracleFirstFailure?: boolean }).__oracleFirstFailure === true;
    if (!replay && !saved && !first) {
      reduce: while (current.candidates) {
        for (const next of current.candidates()) {
          if (++attempts > 1000 || (test && (test.signal.aborted || performance.now() >= test.shrinkUntil))) break reduce;
          let other: Difference | undefined;
          try {
            other = (await evaluate(next))?.failure;
          } catch (error) {
            // A shorter input that fails during setup cannot replace the original law violation.
            if (!test) throw error;
            continue;
          }
          if (!other) continue;
          // Removing a prefix moves checkpoints. Vitest shrinks within the same law.
          const changedLaw = (other.law ?? id) !== (initial.law ?? id);
          if (changedLaw || (!test && (other.checkpoint !== initial.checkpoint || other.difference !== initial.difference))) {
            different.add(JSON.stringify([other.law, other.checkpoint, other.difference]));
            continue;
          }
          current = next;
          failure = other;
          continue reduce;
        }
        break;
      }
    }
    const { checkpoint, difference, values, cause } = failure;
    const law = failure.law ?? id;
    const { seed, path, unit } = current;
    const witness = { law, checkpoint, difference };
    const directory = process.env.TENKEI_SAVE_FAILURES;
    let artifact: string | undefined;
    const saving = directory && !saved && !process.env.TENKEI_PATCH;
    if (saving) {
      artifact = saveCase(directory, { version: 1, property: id, file: projectPath(file),
        original: example.history, reduced: current.history, witness });
    }
    logEvidence({ kind: "violation", id, witness, artifact });
    globalThis.__oracleVerdict?.({ property: id, checkpoint, law });
    // Another seed can miss what only this campaign's seed found. The unit has one name for fixed seeds too.
    const random = select?.kind !== "fixed" && current.route === "random seed";
    event("failed", { seed, path, unit, checkpoint, difference, law, ...(random && { random }) });
    recordReplayResult(true);
    const seeded = test && (select?.kind === "fixed" || current.route === "random seed" || replay);
    const error = new OracleViolation([
      test ? id + " violated at checkpoint " + JSON.stringify(checkpoint) + " (law: " + law + ").\nDifference: " + difference
        : law + " at " + checkpoint + ": " + difference,
      options.law.statement,
      ...(test ? ["History: " + test.stringify(current.history)] : []),
      "Original: " + inspect(example.history),
      "Reduced: " + inspect(current.history),
      ...Array.from(different, item => "Different failure: " + item),
      ...(values ? [inspect(values, { depth: null })] : []),
      ...(artifact ? ["Saved " + artifact] : []),
      ...(saving && !artifact ? ["Case not saved because JSON cannot preserve shared references or accessors."] : []),
    ].join("\n"), { cause });
    if (values) Object.assign(error, values, { showDiff: true });
    const report = [
      ...drawnGuidance(example),
      ...(test && select?.kind === "fixed" ? [test.command()] : []),
      ...(saved ? [] : [replayCommand(current)]),
    ];
    if (seeded) {
      throw new Error([
        "Property failed after " + (replay ? replayRuns : Number(example.path.split(":")[0]) + 1) + " tests",
        `seed: ${seed}, path: "${path}"`, "Counterexample: " + test.stringify(current.history),
        ...report,
      ].join("\n"), { cause: error });
    }
    error.message = [error.message, ...report].join("\n");
    throw error;
  }

  function mutantInput(example: Example<H>) {
    if (!ref || !("constructed" in ref)) return example;
    // Rebuild the selected history from the same seed so the mutant owns a fresh plan.
    for (const fresh of examples(source, config.selection, seed, siblings, onNext, filter)) return fresh;
    throw new OracleModelError(id + " could not rebuild the selected construction");
  }

  async function calibrate(example: Example<H>, result: Result) {
    for (const fault of calibrations) {
      if (replay && config.calibration !== fault.name) continue;
      if (!coverage.pending(fault.name) || !matches(fault.history, example, options.label?.(example.history))) continue;
      oracleRoute("calibration");
      const changed = await evaluate("driver" in fault ? mutantInput(example) : example, fault, undefined,
        select?.kind === "calibration" && "corrupt" in fault ? result : undefined);
      if (!changed && !fault.history) continue;
      const failure = changed?.failure;
      const difference = fault.difference;
      if (select?.kind === "calibration") {
        const context = id + ': calibration "' + fault.name + '"';
        const reject = (message: string): never => {
          throw new Error(context + " " + message + "\n" + replayCommand(example, fault.name));
        };
        const search = !fault.history && "driver" in fault;
        if (!changed) reject("selected corruption did not apply");
        if (!failure && search) continue;
        if (!failure) return reject("ran the mutant, but the check passed it");
        const law = failure.law ?? id;
        if (law !== fault.law && search) continue;
        if (law !== fault.law) reject('expected law "' + fault.law + '", but the check reported law "' + law + '"');
        if (difference !== undefined) {
          if (typeof failure.difference !== "string") reject("received a difference that is not text");
          const matched = typeof difference === "string" ? failure.difference.includes(difference)
            : failure.difference.search(difference) !== -1;
          if (!matched && search) continue;
          if (!matched) reject("expected " + String(difference) + ", but the check reported difference " + JSON.stringify(failure.difference));
        }
      } else if (!failure || (failure.law ?? id) !== fault.law || failure.cause ||
          (difference instanceof RegExp ? !difference.test(failure.difference) :
            difference !== undefined && difference !== failure.difference)) {
        throw new OracleModelError(id + " failed calibration " + fault.name + "\n" + replayCommand(example, fault.name));
      }
      coverage.calibrated(fault.name);
    }
    if (select) return;
    for (const { name, probe } of probes) {
      const controls = options.probeHistories?.[name];
      const entered = result.reached.has(name);
      const ref = entered ? controls?.entered : controls?.notEntered;
      if (!matches(ref, example, options.label?.(example.history))) continue;
      const key = "probe:" + name + ":" + entered;
      if (checkedProbes.has(key)) continue;
      const controlsToCheck: ProbeControl[] = [
        { kind: "force", detail: { name: probe, entered: !entered } },
        { kind: "omit", detail: probe },
      ];
      for (const control of controlsToCheck) {
        const mutant = await evaluate(example, undefined, control);
        if (mutant?.failure?.checkpoint !== "states") throw new OracleModelError("Probe calibration failed for " + name);
      }
      checkedProbes.add(key);
    }
  }

  if (saved) {
    const example: Example<H> = { history: saved.reduced as H, seed: 0, route: "fixed history", path: "0" };
    oracleRoute(example.route);
    const result = await evaluate(example);
    if (!result) throw new OracleModelError("Missing regression result");
    if (result.failure) return fail(example, result.failure);
    const strict = process.env.TENKEI_STRICT === "1";
    if (strict) checkRepeat(id, example, result, await evaluate(example));
    logEvidence({ kind: "regression", id, file: saved.file, visit: strict ? visit(example, result) : undefined });
    return;
  }
  const evidence = process.env.TENKEI_VERIFICATION ? lawEvidence(options, source, file, wasm) : undefined;
  const observing = process.env.TENKEI_OBSERVE;
  const observed = observing && !fault && select?.kind !== "determinism" ? createHash("sha256") : undefined;
  let repeatsLeft = options.repeatFirst ?? (select ? 0 : 1);
  let nextPath: string | undefined;
  const onNext = process.env.TENKEI_ORACLE_EVENTS ? (path: string) => { nextPath = path; } : undefined;
  const counts = select?.kind === "fixed" || select?.kind === "random"
    ? new Map(names.slice().sort().map(name => [name, 0])) : undefined;
  if (select?.kind === "reach" && "enumerated" in source) {
    oracleRoute("calibration");
    const totals = new Map(names.slice().sort().map(name => [name, 0]));
    for (const [index, history] of source.enumerated.entries()) {
      const cached = select.entries.get(index);
      let reached = cached;
      if (!reached) {
        const example: Example<H> = { history, seed, route: "calibration", path: String(index) };
        try {
          reached = (await evaluate(example))!.reached;
        } catch {
          // A history that failed before judgment contributes no reach. Its own case reports the error.
          continue;
        }
      }
      for (const name of reached) {
        if (!cached && !totals.has(name)) throw new Error(id + ': a history entered "' + name + '", which the property does not declare.');
        if (totals.has(name)) totals.set(name, totals.get(name)! + 1);
      }
    }
    const missed = names.slice(0, required).filter(name => !totals.get(name));
    if (missed.length) throw new Error(id + ": no enumerated history entered " + missed.join(", "));
    process.stdout.write(id + " enumerated reach " + JSON.stringify(Object.fromEntries(totals)) + "\n");
    return;
  }
  if (select && "arbitrary" in source) {
    source = { ...source, fixedSeeds: select.kind === "fixed" ? [select.seed] : [],
      bases: fault ? 1 : source.bases,
      ...(fault || select.kind === "determinism" ? {
        drawnBases: 0, constructed: source.constructed?.map(c => ({ ...c, drawnBases: 0 })),
      } : {}),
      runs: fault ? 100 : select.kind === "determinism" ? 3 : source.runs };
  }
  if (select?.kind === "case" && "enumerated" in source) {
    select.entries.set(select.index, new Set());
    source = { ...source, enumerated: [source.enumerated[select.index]] };
  }
  const fixedName = select?.kind === "history" ? select.name : select?.kind === "determinism" ? select.fixed : undefined;
  const selectedUnit = ref && "fixed" in ref ? "fixed history: " + ref.fixed
    : ref && "constructed" in ref ? "random seed: " + ref.constructed
    : fixedName !== undefined ? "fixed history: " + fixedName
    : select && "name" in select && select.name !== undefined ? "random seed: " + select.name : undefined;
  const filter = { fixedSeedOnly: select?.kind === "fixed", unit: selectedUnit,
    unscaled: select?.kind === "calibration" || select?.kind === "determinism" };
  for (const example of examples(source, config.selection, seed, siblings, onNext, filter)) {
    if (select?.kind === "determinism") {
      if (select.index !== undefined && example.path !== String(select.index)) continue;
      if ("enumerated" in source && Number(example.path) % Math.ceil(source.enumerated.length / 8)) continue;
    }
    if (fault && !matches(ref, example, options.label?.(example.history))) continue;
    if (replay) replayRuns++;
    if (expectedCase && (hasSharedReferenceOrAccessor(example.history) || !isDeepStrictEqual(example.history, expectedCase.reduced))) {
      throw new OracleModelError(`Replay input mismatch for ${id}, seed ${seed}, path ${example.path}. Check the generator or use tenkei replay-case.`);
    }
    oracleRoute(fault || select?.kind === "determinism" ? "calibration"
      : select?.kind === "fixed" || (!replay && select?.kind === "random" && config.selection.seed !== null) ? "fixed seed" : example.route);
    let result: Result | undefined;
    try {
      result = await withLawWork(id, work?.ratio, () => evaluate(example), example);
    } catch (cause) {
      if (!test || (select?.kind !== "fixed" && select?.kind !== "random") ||
          test.signal.aborted) throw cause;
      const kind = (error: unknown) => error instanceof OracleDataError ? "data"
        : error instanceof OracleModelError ? "model" : "setup";
      let current = example;
      let failure = cause;
      let attempts = 0;
      reduce: while (!replay && current.candidates) {
        for (const next of current.candidates()) {
          if (++attempts > 1000 || test.signal.aborted || performance.now() >= test.shrinkUntil) break reduce;
          try {
            await evaluate(next);
          } catch (error) {
            if (kind(error) !== kind(cause)) continue;
            current = next;
            failure = error;
            continue reduce;
          }
        }
        break;
      }
      recordReplayResult(true);
      throw new Error([
        "Property failed after " + (replay ? replayRuns : Number(example.path.split(":")[0]) + 1) + " tests",
        `seed: ${current.seed}, path: "${current.path}"`,
        "Counterexample: " + test.stringify(current.history),
        ...drawnGuidance(example),
        ...(select.kind === "fixed" ? [test.command()] : []),
        replayCommand(current),
      ].join("\n"), { cause: failure });
    }
    if (!result && fault && !ref) continue;
    if (!result) throw new OracleModelError("No driver trace for " + id);
    if (select?.kind === "determinism") {
      const second = await evaluate(example, undefined, undefined, result);
      try {
        if (!isDeepStrictEqual(result.calls, second?.calls)) throw new Error("probe calls differ");
        checkRepeat(id, example, result, second);
      } catch (cause) {
        throw new Error(id + ": two runs of " + (example.unit ?? "case " + example.path) + " differed. " + String(cause), { cause });
      }
      if ("enumerated" in source) continue;
      break;
    }
    if (select?.kind === "case" && !test?.signal.aborted) select.entries.set(select.index, result.reached);
    if (fault && result.failure && !ref) continue;
    if (select && (source.states || source.measured)) {
      for (const state of result.reached) {
        if (!names.includes(state)) {
          const reason = 'a history entered "' + state + '", which the property does not declare.';
          if (ref && fault) throw new Error(id + ": calibration " + fault.name + " selected clean run failed: " + reason);
          throw new Error(id + ": " + reason);
        }
      }
    }
    if (fault) {
      if (result.failure) throw new Error(id + ": calibration " + fault.name + " selected clean run failed");
      if (ref && example.enters?.some(state => !result.reached.has(state))) {
        throw new Error(id + ": calibration " + fault.name + " selected history did not enter its states");
      }
      if (ref && forced && result.reached.has(forced.state) === forced.entered) {
        throw new Error(id + ": calibration " + fault.name + " selected history did not enter the required opposite clean probe premise");
      }
      await calibrate(example, result);
      if (!coverage.pending(fault.name)) break;
      continue;
    }
    if (result.failure) {
      evidence?.recordQuint(example, result);
      evidence?.conformance();
      await fail(example, result.failure);
    }
    if (select && example.enters) {
      const missing = example.enters.filter(name => !result.reached.has(name));
      if (missing.length && "name" in select) {
        const kind = select.kind === "history" ? "fixed" : "constructed";
        const detail = id + ": " + kind + ' history "' + select.name + '" did not enter ' + missing.join(", ");
        recordReplayResult(true);
        if (select.kind === "history") throw new Error(detail + "\n" + replayCommand(example));
        throw new Error([
          "Property failed at " + detail,
          `seed: ${example.seed}, path: "${example.path}"`,
          "Counterexample: " + inspect(example.history, { depth: null, customInspect: false }),
          ...drawnGuidance(example),
          ...(test && select.kind === "fixed" ? [test.command()] : []),
          replayCommand(example),
        ].join("\n"));
      }
    }
    try {
      if (counts) for (const name of result.reached) counts.set(name, (counts.get(name) ?? 0) + 1);
      if (!test || "arbitrary" in source || source.states || source.measured) {
        coverage.observe([...result.reached], [...example.enters ?? []]);
      }
    } catch (cause) {
      recordReplayResult(true);
      const reason = cause instanceof Error ? cause.message : String(cause);
      throw new OracleModelError(id + ": " + reason + "\n" + replayCommand(example), { cause });
    }
    if (replay) {
      if (config.calibration !== null) {
        const selected = calibrations.find(fault => fault.name === config.calibration);
        if (!selected || !matches(selected.history, example, options.label?.(example.history))) {
          throw new OracleModelError("Replay does not select calibration " + config.calibration);
        }
        await calibrate(example, result);
        if (coverage.pending(selected.name)) throw new OracleModelError("Calibration never ran: " + selected.name);
      }
      continue;
    }
    if (repeatsLeft > 0 || process.env.TENKEI_STRICT === "1") {
      repeatsLeft--;
      const repeated = await evaluate(example);
      checkRepeat(id, example, result, repeated);
    }
    evidence?.recordQuint(example, result);
    evidence?.observe(example, result);
    observed?.update(JSON.stringify(encodeOracleData(result.observations)));
    await calibrate(example, result);
  }
  if (config.selection.kind === "replay") {
    if (!replayRuns) throw new OracleModelError("Replay did not select a history");
    const { path, unit } = config.selection;
    event("replay", { seed, path, unit: unit ?? undefined, caseChecked: expectedCase !== undefined, replayRuns, nextPath });
    recordReplayResult(false);
    return;
  }
  if (!select) for (const [name, refs] of Object.entries(options.probeHistories ?? {})) {
    if (!checkedProbes.has("probe:" + name + ":false") || (refs.entered && !checkedProbes.has("probe:" + name + ":true"))) {
      throw new OracleModelError("Missing probe calibration history for " + name);
    }
  }
  if (!test?.signal.aborted && counts && (select?.kind === "fixed" || select?.kind === "random")) {
    const label = select.kind === "fixed" ? "fixed seed " + select.seed : "random seed";
    process.stdout.write(id + " " + label + ": " + select.name + " reach " + JSON.stringify(Object.fromEntries(counts)) + "\n");
  } else if (!select) coverage.finish(id);
  if (fault && coverage.pending(fault.name)) throw new Error(id + ": calibration " + fault.name + " found no history");
  evidence?.finish();
  if (observed) appendFileSync(observing!, JSON.stringify([id, JSON.stringify(select && { ...select, entries: undefined }) ?? "", observed.digest("hex")]) + "\n");
  event("passed");
}
