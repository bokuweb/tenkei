import type { Arbitrary, FastCheckCampaign, FastCheckReplay } from "./law-arbitrary.ts";
import { loadTenkei } from "./node-loader.ts";
import { runConfig } from "./law-config.ts";
import type { OracleRoute } from "./route.ts";
import type { OracleSelection } from "../ts/config.ts";

export type DeclaredState = string | { name: string; probe: string };
export type ReadonlyHistory<T> = T extends (...args: never[]) => unknown ? T
  : T extends object ? { readonly [K in keyof T]: ReadonlyHistory<T[K]> } : T;
export type ConstructedHistory<H> = {
  name: string; enters: readonly string[]; build: (history: H) => H | ReadonlyHistory<H>; drawnBases?: number;
};
export type FixedHistory<H> = { name: string; history: H; enters?: readonly string[] };
export type EnumeratedHistories<H> = {
  enumerated: readonly H[]; states?: readonly string[]; measured?: readonly string[];
};
type HistoryGenerator<H> = Arbitrary<H> | FastCheckReplay<H> | FastCheckCampaign<H>;
export type GeneratedHistories<H, A extends HistoryGenerator<H> = Arbitrary<H>> = {
  arbitrary: A;
  runs: number;
  fixedSeeds?: readonly number[];
  fixed?: readonly FixedHistory<H>[];
  constructed?: readonly ConstructedHistory<H>[];
  states?: readonly DeclaredState[];
  measured?: readonly DeclaredState[];
  bases?: number;
  drawnBases?: number;
};
type GeneratedSource<H> = GeneratedHistories<H, HistoryGenerator<H>>;
export type Source<H> = EnumeratedHistories<H> | GeneratedSource<H>;
export type CalibrationHistory = { fixed: string } | { constructed: string } | { enumerated: number | string };
export type ProbeHistories = { entered?: CalibrationHistory; notEntered: CalibrationHistory };

const wasm = await loadTenkei();

type Batch = {
  start: number;
  end: number;
  seed: number;
  sample: number | null;
  route: OracleRoute;
  unit: string | null;
  construction: number | null;
  shrink: number[];
};

export type Example<H> = {
  history: H;
  route: OracleRoute;
  seed: number;
  path: string;
  unit?: string;
  ref?: CalibrationHistory;
  enters?: readonly string[];
  candidates?: () => Iterable<Example<H>>;
};

const membershipHint = "`.map` needs an unmapper (its second argument). " +
  "`fc.constant`/`fc.constantFrom` take back only primitives or the same object reference, " +
  "so build objects with `fc.record`/`fc.tuple` over primitive leaves. " +
  "`.chain`, `fc.func`, and `fc.commands` cannot take a value back.";

export function validateCampaign<H>(id: string, source: Source<H>) {
  if (!("arbitrary" in source) || !("samples" in source.arbitrary)) return;
  if (source.states || source.measured) {
    const required = (source.states ?? []).map(state => typeof state === "string" ? state : state.name);
    const constructions = source.constructed ?? [];
    const named = new Set(constructions.flatMap(item => item.enters));
    const missing = required.filter(name => !named.has(name));
    if (missing.length) throw new Error(`${id}: no constructed history enters ${missing.join(", ")}`);
    for (const item of constructions) {
      const extra = item.enters.filter(name => !required.includes(name));
      if (extra.length) {
        throw new Error(`${id}: constructed history "${item.name}" names undeclared states ${extra.join(", ")}`);
      }
    }
  }
  if (source.constructed?.some(item => item.name === "generated")) {
    throw new Error(`${id}: constructed history "generated" has the name of a campaign's generated unit`);
  }
  for (const kind of ["constructed", "fixed"] as const) {
    const names = new Set<string>();
    for (const { name } of source[kind] ?? []) {
      if (names.has(name)) throw new Error(`${id}: two ${kind} histories are named "${name}"`);
      names.add(name);
    }
  }
  const { samples, constructed: shrinker } = source.arbitrary;
  if (!shrinker) {
    if (source.constructed?.length) throw new Error("Pass the fast-check arbitrary to fastCheckCampaign for constructed histories");
    return;
  }
  for (const [index, fixed] of (source.fixed ?? []).entries()) {
    if (!shrinker.canShrinkWithoutContext(fixed.history)) {
      throw new Error(`${id}: fixed history ${index} ("${fixed.name}") cannot shrink because canShrinkWithoutContext returned false. ${membershipHint}`);
    }
  }
  if (!source.constructed?.length) return;
  const first = source.fixedSeeds?.[0] ?? 0;
  for (const [index, construct] of source.constructed.entries()) {
    const label = id + ': constructed history "' + construct.name + '"';
    let history;
    try {
      const bases = samples({ seed: first + index, numRuns: 1 });
      if (bases.length !== 1) throw new Error("Incomplete fast-check construction bases");
      history = construct.build(bases[0]);
    } catch (cause) {
      const reason = cause instanceof Error ? cause.message : String(cause);
      throw new Error("oracleProperty " + label + " threw while it was built for registration: " + reason, { cause });
    }
    if (!shrinker.canShrinkWithoutContext(history)) {
      throw new Error(label + " cannot shrink because canShrinkWithoutContext returned false. " + membershipHint);
    }
  }
}

function* constructedBatch<H>(
  arbitrary: FastCheckCampaign<H>,
  construct: ConstructedHistory<H>,
  batch: Batch,
): Generator<Example<H>> {
  const shrinker = arbitrary.constructed!;
  const { start, end, seed, route, unit } = batch;
  const bases = arbitrary.samples({ seed: batch.sample!, numRuns: end });
  if (bases.length !== end) throw new Error("Incomplete fast-check construction bases");
  const from = (history: H, path: string, context?: unknown): Example<H> => ({
    history, seed, route, unit: unit!, path,
    *candidates() {
      let index = 0;
      for (const next of shrinker.shrink(history, context)) {
        yield from(next.value, path + ":" + index++, next.context);
      }
    },
  });
  for (let i = start; i < end; i++) {
    const history = construct.build(bases[i]) as H;
    if (!shrinker.canShrinkWithoutContext(history)) {
      throw new Error("Cannot shrink constructed history " + construct.name);
    }
    const root = from(history, String(i));
    root.enters = construct.enters;
    root.ref = { constructed: construct.name };
    yield replayAt(root, batch.shrink);
  }
}

function* campaignBatch<H>(
  arbitrary: FastCheckCampaign<H>, batch: Batch, siblings: number, onNext?: (path: string) => void,
): Generator<Example<H>> {
  const { route, unit, start, end, shrink } = batch;
  // fast-check reports the signed 32-bit sample seed. Guarded replays match it exactly.
  const seed = route === "random seed" ? batch.sample! : batch.seed;
  const from = (history: H, path: string): Example<H> => ({
    history, seed, route, unit: unit!, path,
    candidates: () => children(path, 0, Infinity),
  });
  function* children(parent: string, index: number, remaining: number): Generator<Example<H>, number | undefined> {
    while (remaining > 0) {
      const numRuns = Math.min(8, remaining);
      const values = arbitrary.samples({ seed, path: parent + ":" + index, numRuns });
      if (values.length > numRuns) throw new Error("Too many fast-check shrink candidates");
      for (const value of values) yield from(value, parent + ":" + index++);
      if (values.length < numRuns) return;
      remaining -= values.length;
    }
    return index;
  }
  const path = [start, ...shrink].join(":");
  const values = arbitrary.samples({ seed, numRuns: end - start, ...(start || shrink.length ? { path } : {}) });
  if (values.length !== end - start) throw new Error("Incomplete fast-check history batch");
  for (const [index, history] of values.entries()) {
    yield from(history, index === 0 ? path : String(start + index));
  }
  if (siblings) {
    const parent = [start, ...shrink.slice(0, -1)].join(":");
    const next = yield* children(parent, shrink.at(-1)! + 1, siblings);
    if (onNext && next !== undefined) {
      const path = parent + ":" + next;
      if (arbitrary.samples({ seed, path, numRuns: 1 }).length) onNext(path);
    }
  }
}

function generated<H>(
  arbitrary: Arbitrary<H> | FastCheckReplay<H>,
  construct: ConstructedHistory<H> | undefined,
  batch: Batch,
  index: number,
): Example<H> {
  if ("replay" in arbitrary) {
    const path = [index, ...batch.shrink].join(":");
    const histories = arbitrary.replay({ seed: batch.seed, path, numRuns: 1 });
    if (histories.length !== 1) throw new Error("Replay path must select one fast-check history");
    return { history: histories[0], seed: batch.seed, path, unit: batch.unit!, route: batch.route };
  }
  const from = (base: H, path: string): Example<H> => {
    return {
      history: construct ? construct.build(structuredClone(base)) as H : base,
      seed: batch.seed, path, unit: batch.unit!, enters: construct?.enters,
      ref: construct && { constructed: construct.name },
      route: batch.route,
      *candidates() {
        let child = 0;
        for (const next of arbitrary.shrink(base)) yield from(next, path + ":" + child++);
      },
    };
  };
  return replayAt(from(arbitrary.sample(batch.sample!, index), String(index)), batch.shrink);
}

function replayAt<H>(example: Example<H>, path: readonly number[]) {
  for (const index of path) {
    let child = 0;
    let next: Example<H> | undefined;
    for (const candidate of example.candidates?.() ?? []) {
      if (child++ === index) {
        next = candidate;
        break;
      }
    }
    if (!next) throw new Error("Replay path selects an absent shrink candidate");
    example = next;
  }
  return example;
}

export function* examples<H>(
  source: Source<H>, selection: OracleSelection, seed: number, siblings = 0, onNext?: (path: string) => void,
  selectionOptions?: { fixedSeedOnly: boolean; unit?: string; unscaled: boolean },
): Generator<Example<H>> {
  if (siblings && (selection.kind !== "replay" || selection.unit !== "random seed: generated" ||
      !selection.path.includes(":") || !("arbitrary" in source) || !("samples" in source.arbitrary))) {
    throw new Error("Replay siblings require a fastCheckCampaign random seed: generated shrink path");
  }
  if ("enumerated" in source && "arbitrary" in source) throw new Error("Cannot mix enumerated and generated histories");
  if ("arbitrary" in source && "replay" in source.arbitrary &&
      (selection.kind !== "replay" || selection.unit !== "random seed: generated")) {
    throw new Error("fastCheckReplay requires a replay of the random seed: generated unit");
  }
  if ("arbitrary" in source && "samples" in source.arbitrary && source.constructed?.length && !source.arbitrary.constructed) {
    throw new Error("Pass the fast-check arbitrary to fastCheckCampaign for constructed histories");
  }
  const plan = new wasm.HistoryPlan(JSON.stringify({
    seed, replay: selection.kind === "replay" ? selection : null,
    source: "enumerated" in source ? { kind: "enumerated", count: source.enumerated.length } : {
      kind: "generated", runs: source.runs, multiplier: selectionOptions?.unscaled ? 1 : runConfig().multiplier,
      seeds: source.fixedSeeds ?? [], fixed: source.fixed?.map(item => item.name) ?? [],
      bases: source.bases ?? 5, constructed_first: "samples" in source.arbitrary,
      constructed: source.constructed?.map(item => ({
        name: item.name, drawn: item.drawnBases ?? source.drawnBases ?? 0,
      })) ?? [],
    },
  }));
  try {
    for (let json; (json = plan.nextBatch()) !== undefined;) {
      const batch: Batch = JSON.parse(json);
      if (selectionOptions?.unit && batch.unit !== selectionOptions.unit) continue;
      // A fixed construction can append a suffix from the campaign seed before the full random batch.
      if (selectionOptions?.fixedSeedOnly && batch.route === "random seed" && batch.start === 0) break;
      if ("enumerated" in source) {
        for (let i = batch.start; i < batch.end; i++) {
          yield { history: source.enumerated[i], route: batch.route, seed: batch.seed, path: String(i), ref: { enumerated: i } };
        }
      } else if (batch.sample === null) {
        const fixed = source.fixed![batch.start];
        yield {
          history: fixed.history, seed: batch.seed, unit: batch.unit!, route: batch.route, path: String(batch.start),
          ref: { fixed: fixed.name }, enters: fixed.enters,
        };
      } else if ("samples" in source.arbitrary) {
        if (batch.construction === null) yield* campaignBatch(source.arbitrary, batch, siblings, onNext);
        else yield* constructedBatch(source.arbitrary, source.constructed![batch.construction], batch);
      } else {
        const construct = batch.construction === null ? undefined : source.constructed![batch.construction];
        for (let i = batch.start; i < batch.end; i++) {
          yield generated(source.arbitrary, construct, batch, i);
        }
      }
    }
  } finally {
    plan.free();
  }
}
