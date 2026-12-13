import type { Arbitrary } from "./law-arbitrary.ts";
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
export type GeneratedHistories<H> = {
  arbitrary: Arbitrary<H>;
  runs: number;
  fixedSeeds?: readonly number[];
  fixed?: readonly FixedHistory<H>[];
  constructed?: readonly ConstructedHistory<H>[];
  states?: readonly DeclaredState[];
  measured?: readonly DeclaredState[];
  bases?: number;
  drawnBases?: number;
};
export type Source<H> = EnumeratedHistories<H> | GeneratedHistories<H>;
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

function generated<H>(source: GeneratedHistories<H>, batch: Batch, index: number): Example<H> {
  const construct = batch.construction === null ? undefined : source.constructed![batch.construction];
  function from(base: H, path: string): Example<H> {
    return {
      history: construct ? construct.build(structuredClone(base)) as H : base,
      seed: batch.seed, path, unit: batch.unit!, enters: construct?.enters,
      ref: construct && { constructed: construct.name },
      route: batch.route,
      *candidates() {
        let child = 0;
        for (const next of source.arbitrary.shrink(base)) yield from(next, path + ":" + child++);
      },
    };
  }
  return replayAt(from(source.arbitrary.sample(batch.sample!, index), String(index)), batch.shrink);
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
