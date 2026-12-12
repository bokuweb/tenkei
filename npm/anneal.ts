import { execFile } from "node:child_process";
import { isDeepStrictEqual, promisify } from "node:util";
import type { Json } from "../ts/index.ts";
import { featureArgs, type ProofFeatures } from "./proof-features.ts";

const exec = promisify(execFile);
export type AnnealReceipt = Record<string, Json> & {
  schema_version: 3;
  status: "selected_unit_verified" | "crate_verified";
};

type Instance = { path: string; args: string[] };
type DiagnosticTrait = "core::fmt::Debug" | "core::fmt::Display" | "core::error::Error";
export type AnnealRequest = string | ProofFeatures & {
  manifestPath: string;
  proofDir: string;
  excludeTrait?: DiagnosticTrait | DiagnosticTrait[];
  select?: string | string[];
  instantiate?: Instance | Instance[];
};

function list<T>(value: T | T[] | undefined): T[] {
  if (value === undefined) return [];
  if (Array.isArray(value) && value.length === 0) throw new Error("Expected a nonempty selection");
  return Array.isArray(value) ? value : [value];
}

function instances(values: Instance[]) {
  return values.map(({ path, args }) => JSON.stringify({ path, args })).sort();
}

export async function proveAnneal(request: AnnealRequest, options: {
  tenkei: string;
  wholeCrate?: boolean;
}): Promise<AnnealReceipt> {
  const args = typeof request === "string" ? ["prove", request]
    : ["prove", "--manifest-path", request.manifestPath, "--proof-dir", request.proofDir];
  const features = typeof request === "string" ? [] : request.features ?? [];
  const noDefaults = typeof request !== "string" && request.noDefaultFeatures;
  if (typeof request !== "string") args.push(...featureArgs(request));
  const roots = typeof request === "string" ? [] : list(request.select);
  const generic = typeof request === "string" ? [] : list(request.instantiate);
  const excluded = typeof request === "string" ? [] : list(request.excludeTrait);
  const selected = roots.length + generic.length > 0;
  if (excluded.length && (selected || options.wholeCrate)) {
    throw new Error("Trait exclusions conflict with wholeCrate and function selection");
  }
  if (roots.some(name => !name.trim()) || (selected && options.wholeCrate)) {
    throw new Error("Expected either a function selection or crate scope");
  }
  for (const root of roots) args.push("--select", root);
  for (const trait of excluded) args.push("--exclude-trait", trait);
  for (const instance of generic) args.push("--instantiate", JSON.stringify(instance));
  if (options.wholeCrate) args.push("--crate");
  const { stdout } = await exec(options.tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const result = JSON.parse(stdout);
  if (result?.schema_version !== 3 || !Array.isArray(result.taint_reasons)
    || result.taint_reasons.length !== 0 || (result.status !== "crate_verified"
      && (options.wholeCrate || result.status !== "selected_unit_verified"))) {
    throw new Error("Expected an untainted Anneal verification receipt for the requested scope");
  }
  if (options.wholeCrate || (typeof request !== "string" && !selected)) {
    const actual = result.scope?.excluded_traits;
    if (result.status !== "crate_verified" || result.scope?.kind !== "crate"
      || (actual !== undefined && !Array.isArray(actual))
      || !isDeepStrictEqual([...(actual ?? [])].sort(), [...excluded].sort())) {
      throw new Error("Anneal verified a different crate scope");
    }
  }
  if (features.length || noDefaults) {
    const cfg = result.configuration?.cfg;
    if (!Array.isArray(cfg) || features.some(name => !cfg.includes(`feature="${name}"`))
      || (noDefaults && !features.length && cfg.length)) {
      throw new Error("Anneal verified a different feature configuration");
    }
  }
  if (selected && (result.status !== "selected_unit_verified" || result.scope?.kind !== "selected_unit"
    || !Array.isArray(result.scope.roots)
    || !isDeepStrictEqual([...result.scope.roots].sort(), [...roots].sort())
    || !isDeepStrictEqual(instances(result.scope.instantiations ?? []), instances(generic)))) {
    throw new Error("Anneal verified a different selection");
  }
  return result;
}
