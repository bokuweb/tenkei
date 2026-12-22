import type { ObservationRoute } from "./observation.ts";

export const RUNTIME_VIOLATION_EXIT_CODE = 86;
export const RUNTIME_CALL_CUT_EXIT_CODE = 87;

export type Comparison = "<" | "<=" | ">" | ">=" | "==" | "!=";
export type SiteCount = {
  evaluations: number;
  infections: number;
  original_true: number;
};

type TestCallMeterBinding = { free(): void };

export type MutationBindings = {
  TestCallMeter: new (budget: string) => TestCallMeterBinding;
  MutationSwitch: new (active?: string) => {
    declare(site: string): void;
    enableCallBudget(key: string, budget?: string): void;
    enableTestCallBudget(key: string, meter: TestCallMeterBinding): void;
    enableProgressTracking(key: string): void;
    descendantCounts(): string;
    completedDescendantCounts(): string;
    mergeDescendantCounts(batch: string): void;
    mergeDescendantSnapshot(current: string, previous?: string): void;
    validateDescendantSnapshot(current: string, previous?: string): void;
    mergeDescendantCutoff(current: string, previous: string | undefined, cut: string, forwarded?: boolean): void;
    evidence(observation: string, work?: string, clocked?: boolean): string;
    choose(site: string, original: boolean, replacement: boolean): boolean;
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean;
    count(site: string): string;
    free(): void;
  };
};

type RuntimeCallLimit = {
  key: ObservationRoute;
  active_site: string;
  limit: number;
};

export type RuntimeCallBudget = RuntimeCallLimit & {
  baseline?: "clocked" | "unstable";
};

export type RuntimeTestCallBudget = Omit<RuntimeCallBudget, "key"> & Pick<ObservationRoute, "law" | "test">;

const meterBinding = Symbol("test call meter binding");
export type RuntimeTestCallMeter = {
  [meterBinding]: TestCallMeterBinding;
  free(): void;
};

export type RuntimeCallCutReceipt = RuntimeCallLimit & {
  evaluations: number;
  selected_infections: number;
};

/** The comparison after the configured call limit was blocked. */
export class RuntimeCallCut extends Error {
  readonly receipt: RuntimeCallCutReceipt;
  readonly clocked: boolean;

  constructor(receipt: RuntimeCallCutReceipt, clocked = false) {
    super("Runtime comparison budget exceeded");
    this.name = "RuntimeCallCut";
    this.receipt = receipt;
    this.clocked = clocked;
  }
}

function checkRouteNumbers({ route }: ObservationRoute): void {
  const value = route.kind === "fixed_seed" ? route.seed
    : route.kind === "enumerated_case" ? route.index
    : 0;
  if (!Number.isSafeInteger(value)) throw new RangeError("Runtime history numbers must be safe integers");
}

function checkBudgetNumbers(budget: RuntimeCallLimit): void {
  checkRouteNumbers(budget.key);
  checkLimit(budget.limit);
}

function checkLimit(limit: number): void {
  if (!Number.isSafeInteger(limit) || !Number.isSafeInteger(limit + 1)) {
    throw new RangeError("Runtime call budget and its first blocked call must be safe integers");
  }
}

function checkCutNumbers(cut: RuntimeCallCutReceipt): void {
  checkBudgetNumbers(cut);
  if (![cut.evaluations, cut.selected_infections].every(Number.isSafeInteger)) {
    throw new RangeError("Runtime call cut counts must be safe integers");
  }
}

function rethrowRuntimeCallCut(
  error: unknown,
  onCallCut?: (cut: RuntimeCallCut, comparison: boolean) => void,
  comparison = false,
): never {
  if (typeof error === "object" && error !== null &&
    "name" in error && error.name === "RuntimeCallCut" &&
    "receiptJson" in error && typeof error.receiptJson === "string") {
    const receipt: RuntimeCallCutReceipt = JSON.parse(error.receiptJson);
    checkCutNumbers(receipt);
    const cut = new RuntimeCallCut(receipt, "clocked" in error && error.clocked === true);
    onCallCut?.(cut, comparison);
    throw cut;
  }
  throw error;
}

/** Share one test's comparison limit across its reproducible routes. */
export function createTestCallMeter(
  bindings: Pick<MutationBindings, "TestCallMeter">,
  budget: RuntimeTestCallBudget,
): RuntimeTestCallMeter {
  checkLimit(budget.limit);
  const core = new bindings.TestCallMeter(JSON.stringify(budget));
  return { [meterBinding]: core, free: () => core.free() };
}

/** Measure the clean decision and execute the named mutation, when selected. */
export function createMutationSwitch(
  bindings: MutationBindings,
  active?: string,
  onCallCut?: (cut: RuntimeCallCut, comparison: boolean) => void,
  onComparison?: () => void,
) {
  const core = new bindings.MutationSwitch(active);
  return {
    declare(site: string): void {
      core.declare(site);
    },
    enableCallBudget(key: ObservationRoute, budget?: RuntimeCallBudget): void {
      checkRouteNumbers(key);
      if (budget !== undefined) checkBudgetNumbers(budget);
      core.enableCallBudget(JSON.stringify(key), budget === undefined ? undefined : JSON.stringify(budget));
    },
    enableTestCallBudget(key: ObservationRoute, meter: RuntimeTestCallMeter): void {
      checkRouteNumbers(key);
      core.enableTestCallBudget(JSON.stringify(key), meter[meterBinding]);
    },
    enableProgressTracking(key: ObservationRoute): void {
      checkRouteNumbers(key);
      core.enableProgressTracking(JSON.stringify(key));
    },
    descendantCounts(): string {
      try {
        return core.descendantCounts();
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut);
      }
    },
    completedDescendantCounts(): string {
      return core.completedDescendantCounts();
    },
    mergeDescendantCounts(batch: string): void {
      try {
        core.mergeDescendantCounts(batch);
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut);
      }
    },
    mergeDescendantSnapshot(current: string, previous?: string): void {
      try {
        core.mergeDescendantSnapshot(current, previous);
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut);
      }
    },
    validateDescendantSnapshot(current: string, previous?: string): void {
      core.validateDescendantSnapshot(current, previous);
    },
    mergeDescendantCutoff(current: string, previous: string | undefined, cut: RuntimeCallCutReceipt, forwarded?: true): void {
      checkCutNumbers(cut);
      try {
        core.mergeDescendantCutoff(current, previous, JSON.stringify(cut), forwarded);
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut);
      }
    },
    evidence(observation: string, work?: RuntimeWorkPolicy, clocked?: boolean): string {
      try {
        return core.evidence(observation, work === undefined ? undefined : JSON.stringify(work), clocked);
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut);
      }
    },
    choose(site: string, original: boolean, replacement: boolean): boolean {
      try {
        const decision = core.choose(site, original, replacement);
        onComparison?.();
        return decision;
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut, true);
      }
    },
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean {
      try {
        const decision = core.compareNumbers(site, operator, left, right);
        onComparison?.();
        return decision;
      } catch (error) {
        rethrowRuntimeCallCut(error, onCallCut, true);
      }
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
  bounded_calls?: boolean;
  progress_tracking?: boolean;
  clocked?: boolean;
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

function checkEvidenceNumbers(...runs: readonly (readonly RuntimeEvidence[])[]): void {
  for (const run of runs) {
    for (const record of run) {
      checkRouteNumbers(record.observation.key);
      for (const count of Object.values(record.sites)) {
        if (![count.evaluations, count.infections, count.original_true].every(Number.isSafeInteger)) {
          throw new RangeError("Runtime evidence counts must be safe integers");
        }
      }
    }
  }
}

/** Evaluate runtime captures in any host that can load the Tenkei Wasm module. */
export function classifyRuntimeEvidence(
  bindings: { classifyRuntimeEvidence(source: string): string },
  site: string,
  first: readonly RuntimeEvidence[],
  repeat: readonly RuntimeEvidence[],
  mutant: readonly RuntimeEvidence[],
): RuntimeDiagnostic {
  checkEvidenceNumbers(first, repeat, mutant);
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

/** Derive physical comparison limits for bounded routes from clean captures. */
export function calibrateRuntimeCallBudgets(
  bindings: { calibrateRuntimeCallBudgets(source: string): string },
  site: string,
  first: readonly RuntimeEvidence[],
  repeat: readonly RuntimeEvidence[],
): RuntimeCallBudget[] {
  checkEvidenceNumbers(first, repeat);
  const budgets: RuntimeCallBudget[] = JSON.parse(
    bindings.calibrateRuntimeCallBudgets(JSON.stringify({ site, first, repeat })),
  );
  budgets.forEach(checkBudgetNumbers);
  return budgets;
}

/** Verify that a physical cutoff supplies evidence against the selected mutation. */
export function validateRuntimeCallCut(
  bindings: { validateRuntimeCallCut(source: string): boolean },
  cut: RuntimeCallCutReceipt,
  budgets: readonly RuntimeCallBudget[] | RuntimeTestCallBudget,
  clocked?: boolean,
): boolean {
  return bindings.validateRuntimeCallCut(callCutRequest(cut, budgets, clocked));
}

/** Verify that the receipt matches a physical limit handed to the active run. */
export function matchRuntimeCallCut(
  bindings: { matchRuntimeCallCut(source: string): boolean },
  cut: RuntimeCallCutReceipt,
  budgets: readonly RuntimeCallBudget[] | RuntimeTestCallBudget,
): boolean {
  return bindings.matchRuntimeCallCut(callCutRequest(cut, budgets));
}

function callCutRequest(
  cut: RuntimeCallCutReceipt,
  budgets: readonly RuntimeCallBudget[] | RuntimeTestCallBudget,
  clocked?: boolean,
): string {
  checkCutNumbers(cut);
  if ("limit" in budgets) checkLimit(budgets.limit);
  else budgets.forEach(checkBudgetNumbers);
  return JSON.stringify({ cut, budgets, clocked });
}

export type RuntimeRouteWork = { key: ObservationRoute; calls: bigint };

/** Find completed work on reproducible routes with stable, opted-in clean captures. */
export function runtimeRouteWork(
  bindings: { runtimeRouteWork(source: string): string },
  site: string,
  first: readonly RuntimeEvidence[],
  repeat: readonly RuntimeEvidence[],
  mutant: readonly RuntimeEvidence[],
): RuntimeRouteWork[] {
  checkEvidenceNumbers(first, repeat, mutant);
  const rows: Array<{ key: ObservationRoute; calls: string }> = JSON.parse(
    bindings.runtimeRouteWork(JSON.stringify({ site, first, repeat, mutant })),
  );
  return rows.map(({ key, calls }) => ({ key, calls: BigInt(calls) }));
}

/** Charge completed work in owner order using an exact cumulative budget. */
export function createAggregateWork(
  bindings: {
    AggregateWork: new (cleanOwnerMaxima: string) => {
      readonly limit: string;
      readonly counted: string;
      charge(calls: string): boolean;
      free(): void;
    };
  },
  cleanOwnerMaxima: readonly bigint[],
) {
  const core = new bindings.AggregateWork(JSON.stringify(cleanOwnerMaxima.map((value) => value.toString())));
  return {
    get limit(): bigint {
      return BigInt(core.limit);
    },
    get counted(): bigint {
      return BigInt(core.counted);
    },
    charge(calls: bigint): boolean {
      return core.charge(calls.toString());
    },
    free(): void {
      core.free();
    },
  };
}

/** Use one source revision per plan. Omit unreached sites from each history. */
export type MutationCoverage = {
  targets: readonly number[];
  histories: readonly {
    id: string;
    outcomes: readonly {
      site: number;
      detectedBy: readonly string[];
      /** Optional labels per runner, e.g. "throws:TypeError" or "effects". */
      observations?: Readonly<Record<string, string>>;
    }[];
  }[];
};

/** Select histories that retain distinct detectors and observation labels at each site. */
export function planMutationReplays(
  bindings: { planMutationReplays(input: string): string },
  coverage: MutationCoverage,
): { selected: { id: string; sites: number[] }[]; unreached: number[] } {
  return JSON.parse(bindings.planMutationReplays(JSON.stringify(coverage)));
}

/** Compare ordered event tokens. Equal multiplicities with a mismatch mean reordering. */
export function mutationEffectDifference(
  bindings: { mutationEffectDifference(expected: string, actual: string): string },
  expected: readonly string[],
  actual: readonly string[],
): { first: number; missing: number; extra: number } | null {
  return JSON.parse(bindings.mutationEffectDifference(JSON.stringify(expected), JSON.stringify(actual)));
}
