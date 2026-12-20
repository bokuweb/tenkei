import fc from "fast-check";
import { test } from "vitest";
import {
  fastCheckCampaign, oracleProperty as register,
  type EnumeratedHistories, type GeneratedHistories as Campaign, type OraclePropertyOptions as Options,
} from "./oracles.ts";

export * from "./oracles.ts";

export interface GeneratedHistories<H> extends Omit<Campaign<H>, "arbitrary"> {
  arbitrary: fc.Arbitrary<H>;
}
export type OraclePropertyOptions<H, E, P = H> = Omit<Options<H, E, P>, "histories"> & {
  histories: readonly H[] | EnumeratedHistories<H> | GeneratedHistories<H>;
};

export function oracleProperty<const H, E, P = H>(options: OraclePropertyOptions<H, E, P>) {
  const { histories } = options;
  const source = "arbitrary" in histories ? {
    ...histories,
    arbitrary: fastCheckCampaign(params => fc.sample(histories.arbitrary, params), histories.arbitrary),
  } : histories;
  register({ ...options, histories: source }, (name, body, timeout) => test(name, body, timeout));
}
