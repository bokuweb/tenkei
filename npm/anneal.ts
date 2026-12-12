import { execFile } from "node:child_process";
import { isDeepStrictEqual, promisify } from "node:util";
import type { Json } from "../ts/index.ts";

const exec = promisify(execFile);
export type AnnealReceipt = Record<string, Json> & {
  schema_version: 3;
  status: "selected_unit_verified" | "crate_verified";
};

type Instance = { path: string; args: string[] };
export type AnnealRequest = string | {
  manifestPath: string;
  proofDir: string;
  features?: string[];
  noDefaultFeatures?: boolean;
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
  if (noDefaults) args.push("--no-default-features");
  for (const feature of features) {
    if (!feature || /[,\s]/.test(feature) || feature.startsWith("-")) throw new Error("Expected a Cargo feature name");
    args.push("--features", feature);
  }
  const roots = typeof request === "string" ? [] : list(request.select);
  const generic = typeof request === "string" ? [] : list(request.instantiate);
  const selected = roots.length + generic.length > 0;
  if (roots.some(name => !name.trim()) || (selected && options.wholeCrate)) {
    throw new Error("Expected either a function selection or crate scope");
  }
  for (const root of roots) args.push("--select", root);
  for (const instance of generic) args.push("--instantiate", JSON.stringify(instance));
  if (options.wholeCrate) args.push("--crate");
  const { stdout } = await exec(options.tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const result = JSON.parse(stdout);
  if (result?.schema_version !== 3 || !Array.isArray(result.taint_reasons)
    || result.taint_reasons.length !== 0 || (result.status !== "crate_verified"
      && (options.wholeCrate || result.status !== "selected_unit_verified"))) {
    throw new Error("Expected an untainted Anneal verification receipt for the requested scope");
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
