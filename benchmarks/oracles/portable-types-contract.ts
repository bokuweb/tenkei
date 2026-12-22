import * as api from "../../npm/dist/npm/vitest.js";
import * as upstream from "@tanstack/oracles";

// Check the shared surface separately from the raw module comparison.
export const adapter: api.PortableOracleApi = api;
export const reference: api.PortableOracleApi = upstream;
export const complete: Record<keyof typeof upstream, unknown> = adapter;
export const publicFunctions: Omit<typeof upstream, "oracleFixedSeed"> = adapter;

export function sharedSuite(oracles: api.PortableOracleApi) {
  const fixed = oracles.oracleFixedSeed(42, { numRuns: 3 });
  const count: number = fixed.numRuns;
  const route: upstream.OracleRoute = oracles.oracleRouteOf(fixed);
  const random = oracles.oracleRandomParameters(count, fixed.seed, "shared", [1, 2]);
  const examples: number[] = random.examples;
  const options = oracles.oraclePropertyOptions(count, "shared", { examples });
  const seed: number | undefined = options.seed;
  // @ts-expect-error Upstream can omit the seed.
  options.seed satisfies number;
  // @ts-expect-error Only Tenkei provides direct timer advancement.
  oracles.useOracleClock().advanceBy(10);
  return { route, seed };
}

// Direct Tenkei imports retain the narrower guarantees.
export const seed: number = api.oraclePropertyOptions(3).seed;
export const kind: "pass" = api.pass.kind;
export const difference: string = api.violation("end", "missing").difference;
export const advance: Promise<void> = api.useOracleClock().advanceBy(10);

export function completionSignal(options: api.OraclePropertyOptions<number, number>) {
  const observeUntil = async (_plan: number) => {};
  api.oracleProperty({ ...options, observeUntil });
  // @ts-expect-error Only direct Tenkei registrations can wait on a completion signal.
  adapter.oracleProperty({ ...options, observeUntil });
}
