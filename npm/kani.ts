import { execFile } from "node:child_process";
import { isDeepStrictEqual, promisify } from "node:util";
import { featureArgs, type ProofFeatures } from "./proof-features.ts";

const exec = promisify(execFile);

export type KaniCheck = ProofFeatures & { tenkei: string; source: string; harness: string };
export type KaniResult = {
  backend: "kani"; scope: "bounded_harness"; status: "verified"; harness: string;
  requested_features?: string[]; no_default_features?: boolean;
};

export async function verifyKani(input: KaniCheck): Promise<KaniResult> {
  const check = structuredClone(input);
  const flags = featureArgs(check);
  const { stdout } = await exec(check.tenkei, ["kani", check.source, "--harness", check.harness, ...flags], {
    maxBuffer: 16 * 1024 * 1024,
  });
  const result = JSON.parse(stdout);
  if (result?.backend !== "kani" || result.scope !== "bounded_harness"
    || result.status !== "verified" || result.harness !== check.harness) {
    throw new Error("Kani did not verify the requested harness");
  }
  // The CLI omits both fields for a default request. Validate any supplied metadata.
  const { requested_features, no_default_features } = result;
  if (((flags.length || requested_features !== undefined) && !isDeepStrictEqual(requested_features, check.features ?? []))
    || ((flags.length || no_default_features !== undefined) && no_default_features !== !!check.noDefaultFeatures)) {
    throw new Error("Kani ran with a different Cargo feature request");
  }
  return result;
}
