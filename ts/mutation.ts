import type { ObservationRoute } from "./observation.ts";

export const RUNTIME_VIOLATION_EXIT_CODE = 86;

export type Comparison = "<" | "<=" | ">" | ">=" | "==" | "!=";
export type SiteCount = {
  evaluations: number;
  infections: number;
  original_true: number;
};

export type MutationBindings = {
  MutationSwitch: new (active?: string) => {
    declare(site: string): void;
    evidence(observation: string, work?: string): string;
    choose(site: string, original: boolean, replacement: boolean): boolean;
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean;
    count(site: string): string;
    free(): void;
  };
};

/** Measure the clean decision and execute the named mutation, when selected. */
export function createMutationSwitch(bindings: MutationBindings, active?: string) {
  const core = new bindings.MutationSwitch(active);
  return {
    declare(site: string): void {
      core.declare(site);
    },
    evidence(observation: string, work?: RuntimeWorkPolicy): string {
      return core.evidence(observation, work === undefined ? undefined : JSON.stringify(work));
    },
    choose(site: string, original: boolean, replacement: boolean): boolean {
      return core.choose(site, original, replacement);
    },
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean {
      return core.compareNumbers(site, operator, left, right);
    },
    count(site: string): SiteCount | null {
      return JSON.parse(core.count(site));
    },
    free(): void {
      core.free();
    },
  };
}


export type RuntimeWorkPolicy = { ratio_hundredths?: number };

export type RuntimeEvidence = {
  observation: { key: ObservationRoute; digest: string };
  active: string | null;
  sites: Record<string, SiteCount>;
  work?: RuntimeWorkPolicy;
};

export type RuntimeClassification =
  | "unreached" | "not_infected" | "not_observed" | "extra_work" | "not_judged" | "indeterminate";

export type RuntimeDiagnostic = {
  classification: RuntimeClassification;
  routes: Array<{
    key: ObservationRoute;
    classification: RuntimeClassification;
    work?: { baseline: number; observed: number; ratio_hundredths?: number; exceeded: boolean };
  }>;
};

/** Evaluate runtime captures in any host that can load the Tenkei Wasm module. */
export function classifyRuntimeEvidence(
  bindings: { classifyRuntimeEvidence(source: string): string },
  site: string,
  first: readonly RuntimeEvidence[],
  repeat: readonly RuntimeEvidence[],
  mutant: readonly RuntimeEvidence[],
): RuntimeDiagnostic {
  for (const run of [first, repeat, mutant]) {
    for (const record of run) {
      for (const count of Object.values(record.sites)) {
        if (![count.evaluations, count.infections, count.original_true].every(Number.isSafeInteger)) {
          throw new RangeError("Runtime evidence counts must be safe integers");
        }
      }
    }
  }
  const diagnostic: RuntimeDiagnostic = JSON.parse(
    bindings.classifyRuntimeEvidence(JSON.stringify({ site, first, repeat, mutant })),
  );
  for (const { work } of diagnostic.routes) {
    if (work && ![work.baseline, work.observed].every(Number.isSafeInteger)) {
      throw new RangeError("Runtime work totals must be safe integers");
    }
  }
  return diagnostic;
}
