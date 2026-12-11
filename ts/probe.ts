export type ProbeControl =
  | { kind: "natural" }
  | { kind: "omit"; detail: string }
  | { kind: "force"; detail: { name: string; entered: boolean } };

export type ProbeCount = { evaluations: number; entries: number };

export type ReachMismatch =
  | { kind: "missing"; detail: { name: string; expected: boolean } }
  | { kind: "wrong_entry"; detail: { name: string; expected: boolean; observed: boolean } };

export type WorkViolation = { ratio_hundredths: number; baseline: number; observed: number };

export type ProbeBindings = {
  ProbeRecorder: new (control: string) => {
    record(name: string, entered: boolean): void;
    count(name: string): string;
    compare(expected: string): string;
    free(): void;
  };
  checkWorkBound(ratioHundredths: number, baseline: bigint, observed: bigint): boolean;
};

/** Record production probe calls using the native omission and forcing logic. */
export function createProbes(bindings: ProbeBindings, control: ProbeControl = { kind: "natural" }) {
  const recorder = new bindings.ProbeRecorder(JSON.stringify(control));
  return {
    record(name: string, entered: boolean): void {
      recorder.record(name, entered);
    },
    count(name: string): ProbeCount | null {
      return JSON.parse(recorder.count(name));
    },
    compare(expected: Readonly<Record<string, boolean>>): ReachMismatch | null {
      return JSON.parse(recorder.compare(JSON.stringify(expected)));
    },
    free(): void {
      recorder.free();
    },
  };
}

/** Compare evaluation counts using the same integer ratio as the native oracle. */
export function checkWorkBound(
  bindings: ProbeBindings,
  ratioHundredths: number,
  baseline: number,
  observed: number,
): WorkViolation | null {
  if (!Number.isInteger(ratioHundredths) || ratioHundredths < 100 || ratioHundredths > 0xffffffff) {
    throw new RangeError("Work limit ratio must be a 32-bit integer of at least 100 hundredths");
  }
  if (![baseline, observed].every((count) => Number.isSafeInteger(count) && count >= 0)) {
    throw new RangeError("Work counts must be nonnegative safe integers");
  }
  return bindings.checkWorkBound(ratioHundredths, BigInt(baseline), BigInt(observed))
    ? null
    : { ratio_hundredths: ratioHundredths, baseline, observed };
}
