import { inspect } from "node:util";

export class OracleViolation extends Error {
  override name = "OracleViolation";
  actual?: unknown;
  expected?: unknown;
  showDiff?: boolean;
}

export class OracleModelError extends Error {
  override name = "OracleModelError";
  driverError?: unknown;
}

export class OracleCheckpointFailure extends Error {
  override name = "OracleCheckpointFailure";
  readonly law: string;
  readonly checkpoint: string;

  constructor(law: string, checkpoint: string, cause: unknown) {
    super(law + " at " + checkpoint + ": " + String(cause), { cause });
    this.law = law;
    this.checkpoint = checkpoint;
  }
}

export function atOracleCheckpoint<T>(law: string, checkpoint: string, compare: () => T): T {
  try {
    return compare();
  } catch (error) {
    throw new OracleCheckpointFailure(law, checkpoint, error);
  }
}

type FailureEvidence = { fingerprint: string; trace: string; error: unknown };

export class OracleFailureReport extends AggregateError {
  override name = "OracleFailureReport";
  readonly original: FailureEvidence;
  readonly reduced: FailureEvidence;
  readonly nonReproducing: readonly FailureEvidence[];

  constructor(original: FailureEvidence, reduced: FailureEvidence, nonReproducing: readonly FailureEvidence[]) {
    const evidence = [...new Set([original, reduced, ...nonReproducing])];
    super(evidence.map(item => item.error), [
      "Original failure " + original.fingerprint,
      "Original trace: " + original.trace,
      "Reduced trace: " + reduced.trace,
      ...nonReproducing.map(item => "Different failure " + item.fingerprint + " in " + item.trace),
    ].join("\n"), { cause: original.error });
    this.original = original;
    this.reduced = reduced;
    this.nonReproducing = nonReproducing;
  }
}

function identify(error: unknown): string {
  if (error instanceof AggregateError && error.errors.length) return identify(error.errors[0]);
  if (error instanceof OracleCheckpointFailure) return JSON.stringify(["comparison", error.law, error.checkpoint]);
  return error instanceof Error ? JSON.stringify([error.name, error.message]) : typeof error + " " + String(error);
}

export function createOracleFailureFidelity<H>(describe: (history: H) => string = h => inspect(h, { depth: null })) {
  let original: FailureEvidence | undefined;
  let reduced: FailureEvidence | undefined;
  const others: FailureEvidence[] = [];
  return {
    async run(history: H, body: () => void | Promise<void>) {
      const trace = describe(history);
      try {
        await body();
      } catch (error) {
        const evidence = { fingerprint: identify(error), trace, error };
        original ??= evidence;
        if (original.fingerprint !== evidence.fingerprint) {
          others.push(evidence);
          return;
        }
        reduced = evidence;
        throw new OracleFailureReport(original, reduced, others);
      }
    },
    async assert(campaign: () => Promise<void>) {
      try {
        await campaign();
      } catch (error) {
        if (!original || !reduced) throw error;
        const report = new OracleFailureReport(original, reduced, others);
        throw new AggregateError([error, report], String(error) + "\n" + report.message, { cause: error });
      }
      if (original && reduced) throw new OracleFailureReport(original, reduced, others);
    },
  };
}
