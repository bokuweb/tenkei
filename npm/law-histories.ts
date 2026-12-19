import type { Arbitrary, FastCheckReplay } from "./law-arbitrary.ts";
import { loadTenkei } from "./node.ts";
import { runConfig } from "./law-config.ts";
import type { OracleRoute } from "./route.ts";
import type { OracleSelection } from "../ts/config.ts";

export type DeclaredState = string | { name: string; probe: string };
export type ReadonlyHistory<T> = T extends object ? { readonly [K in keyof T]: ReadonlyHistory<T[K]> } : T;
export type ConstructedHistory<H> = {
  name: string; enters: readonly string[]; build: (history: H) => H | ReadonlyHistory<H>; drawnBases?: number;
};
export type FixedHistory<H> = { name: string; history: H; enters?: readonly string[] };
export type EnumeratedHistories<H> = {
  enumerated: readonly H[]; states?: readonly string[]; measured?: readonly string[];
};
export type GeneratedHistories<H, A extends Arbitrary<H> | FastCheckReplay<H> = Arbitrary<H>> = {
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
type GeneratedSource<H> = GeneratedHistories<H, Arbitrary<H> | FastCheckReplay<H>>;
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

function generated<H>(source: GeneratedSource<H>, batch: Batch, index: number): Example<H> {
  const { arbitrary } = source;
  if ("replay" in arbitrary) {
    const path = [index, ...batch.shrink].join(":");
    const histories = arbitrary.replay({ seed: batch.seed, path, numRuns: 1 });
    if (histories.length !== 1) throw new Error("Replay path must select one fast-check history");
    return { history: histories[0], seed: batch.seed, path, unit: batch.unit!, route: batch.route };
  }
  const construct = batch.construction === null ? undefined : source.constructed![batch.construction];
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

export function* examples<H>(source: Source<H>, selection: OracleSelection, seed: number): Generator<Example<H>> {
  if ("enumerated" in source && "arbitrary" in source) throw new Error("Cannot mix enumerated and generated histories");
  if ("arbitrary" in source && "replay" in source.arbitrary &&
      (selection.kind !== "replay" || selection.unit !== "random seed: generated")) {
    throw new Error("fastCheckReplay requires a replay of the random seed: generated unit");
  }
  const plan = new wasm.HistoryPlan(JSON.stringify({
    seed, replay: selection.kind === "replay" ? selection : null,
    source: "enumerated" in source ? { kind: "enumerated", count: source.enumerated.length } : {
      kind: "generated", runs: source.runs, multiplier: runConfig().multiplier,
      seeds: source.fixedSeeds ?? [], fixed: source.fixed?.map(item => item.name) ?? [],
      bases: source.bases ?? 5,
      constructed: source.constructed?.map(item => ({
        name: item.name, drawn: item.drawnBases ?? source.drawnBases ?? 0,
      })) ?? [],
    },
  }));
  try {
    for (let json; (json = plan.nextBatch()) !== undefined;) {
      const batch: Batch = JSON.parse(json);
      for (let i = batch.start; i < batch.end; i++) {
        if ("enumerated" in source) {
          yield { history: source.enumerated[i], route: batch.route, seed: batch.seed, path: String(i), ref: { enumerated: i } };
        } else if (batch.sample === null) {
          const fixed = source.fixed![i];
          yield {
            history: fixed.history, seed: batch.seed, unit: batch.unit!, route: batch.route, path: String(i),
            ref: { fixed: fixed.name }, enters: fixed.enters,
          };
        } else {
          yield generated(source, batch, i);
        }
      }
    }
  } finally {
    plan.free();
  }
}
