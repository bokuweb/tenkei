import type { InitInput } from "../target/tenkei-wasm/tenkei.js";
import { load } from "./load.ts";

export * from "../ts/index.ts";
export { traceVerdict } from "../ts/oracles.ts";
export { createCampaign, forwardCut } from "../ts/campaign.ts";
export * from "../ts/queue.ts";
export * from "../ts/config.ts";
export * from "../ts/fetch.ts";
export * from "../ts/probe.ts";
export * from "../ts/mutation.ts";
export * from "../ts/observation.ts";

export function loadTenkei(source?: InitInput | Promise<InitInput>) {
  return load(() => source);
}
export * from "../ts/conformance.ts";
