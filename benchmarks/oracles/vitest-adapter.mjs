import { test } from "vitest";
import fc from "fast-check";
import { fastCheckCampaign, oracleProperty as register } from "../../npm/dist/npm/oracles.js";

export * from "../../npm/dist/npm/oracles.js";

export function oracleProperty(options) {
  const { histories } = options;
  const source = "arbitrary" in histories ? {
    ...histories,
    arbitrary: fastCheckCampaign(params => fc.sample(histories.arbitrary, params), histories.arbitrary),
  } : histories;
  return register({ ...options, histories: source }, (name, body, timeout) => test(name, body, timeout));
}
