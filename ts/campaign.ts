import type { Json, Mismatch } from "./index.ts";

export type History = {
  id: string;
  /** Nonnegative safe integer, or omit when the history has no seed. */
  seed?: number | null;
  commands: Json[];
};
export type Checkpoint = { step: number; name: string; expected: Json };
export type Observation = { value: Json; reached: string[] };
type ModelPlan = readonly Checkpoint[] | null;
export type Model = (commands: readonly Json[]) => ModelPlan | Promise<ModelPlan>;
export type Driver = (command: Json) => Observation | Promise<Observation>;
export type DriverFactory = () => Driver | Promise<Driver>;

export type Witness = { checkpoint: string; path: string };
export type Violation = { checkpoint: string; mismatch: Mismatch };
export type Reach = Record<string, number>;
export type Evaluation = { reach: Reach; violation: Violation | null };
export type CampaignReport = { histories: number; reach: Reach };
export type ReplayArtifact = {
  law: string;
  witness: Witness;
  original: History;
  reduced: History;
  shrink_attempts: number;
};

export type ExecutionError =
  | { kind: "invalid_history" }
  | { kind: "model" | "driver_setup"; detail: { message: string } }
  | { kind: "invalid_plan"; detail: { reason: string } }
  | { kind: "driver_step"; detail: { message: string; step: number } };
export type CampaignError =
  | { kind: "empty_campaign" }
  | { kind: "execution"; detail: { history: string; error: ExecutionError } }
  | { kind: "violation"; detail: { history: string; violation: Violation } }
  | { kind: "insufficient_reach"; detail: { report: CampaignReport; missing: Reach } };
export type CalibrationError =
  | { kind: "baseline_execution" | "mutant_execution"; detail: ExecutionError }
  | { kind: "baseline_violation" | "wrong_witness"; detail: Violation }
  | { kind: "mutant_passed" };
export type DeterminismError =
  | { kind: "first_execution" | "second_execution"; detail: ExecutionError }
  | { kind: "plan_changed"; detail: { index: number } }
  | { kind: "observation_changed"; detail: { step: number; first: Observation | null; second: Observation | null } };
export type ReplayError =
  | { kind: "execution"; detail: ExecutionError }
  | { kind: "passed" }
  | { kind: "wrong_witness"; detail: Violation };

export type FailureFingerprint =
  | { kind: "comparison"; detail: { law: string; witness: Witness } }
  | { kind: "driver_setup" | "driver_step"; detail: { message: string } };
export type Failure =
  | { kind: "comparison"; detail: Violation }
  | { kind: "driver_setup"; detail: { message: string } }
  | { kind: "driver_step"; detail: { step: number; message: string } };
export type FailureReplayArtifact = Omit<ReplayArtifact, "witness"> & { fingerprint: FailureFingerprint };
export type FailureReduction = {
  artifact: FailureReplayArtifact;
  original_failure: Failure;
  reduced_failure: Failure;
  non_reproducing: Array<{ history: History; failure: Failure }>;
};
export type FailureReplayError =
  | { kind: "execution"; detail: ExecutionError }
  | { kind: "passed" }
  | { kind: "wrong_failure"; detail: Failure };

export type Result<T, E> = { ok: true; value: T } | { ok: false; error: E };

type ModelCallback = (source: string) => string | Promise<string>;
type DriverCallback = (source: string) => Promise<string>;
type FactoryCallback = () => Promise<DriverCallback>;

export type CampaignBindings = {
  runCampaignOperation(
    request: string,
    model: ModelCallback,
    driver: FactoryCallback,
    mutant?: FactoryCallback,
  ): Promise<string>;
};

function encodeJson(value: unknown): string {
  return JSON.stringify(value, (_key, entry: unknown) => {
    if (entry === undefined || typeof entry === "function" || typeof entry === "symbol") {
      throw new Error("Expected a JSON value");
    }
    if (typeof entry === "number" &&
      (!Number.isFinite(entry) || (Number.isInteger(entry) && !Number.isSafeInteger(entry)))) {
      throw new Error("Number exceeds the safe JSON range");
    }
    return entry;
  });
}

function setup(factory: DriverFactory): FactoryCallback {
  return async () => {
    const driver = await factory();
    if (typeof driver !== "function") throw new Error("Driver factory must return a function");
    return async (source) => encodeJson(await driver(JSON.parse(source)));
  };
}

/** Runs JavaScript callbacks using the same campaign engine as native Rust. */
export function createCampaign(bindings: CampaignBindings, model: Model, driver: DriverFactory) {
  const modelCallback: ModelCallback = (source) => {
    const result = model(JSON.parse(source));
    if (result === null || Array.isArray(result)) return encodeJson(result);
    return Promise.resolve(result).then((plan) => {
      if (plan !== null && !Array.isArray(plan)) {
        throw new Error("Model must return a checkpoint array or null");
      }
      return encodeJson(plan);
    });
  };
  const driverCallback = setup(driver);

  async function invoke<T, E>(request: object, mutant?: DriverFactory): Promise<Result<T, E>> {
    const result = await bindings.runCampaignOperation(
      encodeJson(request), modelCallback, driverCallback, mutant === undefined ? undefined : setup(mutant),
    );
    return JSON.parse(result);
  }

  return {
    evaluate(law: string, history: History) {
      return invoke<Evaluation, ExecutionError>({ operation: "evaluate", law, history });
    },
    run(law: string, histories: readonly History[], requiredReach: Reach = {}) {
      return invoke<CampaignReport, CampaignError>({ operation: "run", law, histories, required_reach: requiredReach });
    },
    calibrate(law: string, history: History, witness: Witness, mutant: DriverFactory) {
      return invoke<Violation, CalibrationError>({ operation: "calibrate", law, history, witness }, mutant);
    },
    verifyDeterminism(law: string, history: History) {
      return invoke<Evaluation, DeterminismError>({ operation: "verify_determinism", law, history });
    },
    shrink(law: string, history: History, budget: number) {
      return invoke<ReplayArtifact, ReplayError>({ operation: "shrink", law, history, budget });
    },
    replay(artifact: ReplayArtifact, which: "original" | "reduced" = "reduced") {
      return invoke<Violation, ReplayError>({ operation: "replay", artifact, which });
    },
    shrinkFailure(law: string, history: History, budget: number) {
      return invoke<FailureReduction, ReplayError>({ operation: "shrink_failure", law, history, budget });
    },
    replayFailure(artifact: FailureReplayArtifact, which: "original" | "reduced" = "reduced") {
      return invoke<Failure, FailureReplayError>({ operation: "replay_failure", artifact, which });
    },
  };
}
