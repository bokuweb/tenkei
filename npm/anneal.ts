import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { Json } from "../ts/index.ts";

const exec = promisify(execFile);
export type AnnealReceipt = Record<string, Json> & {
  schema_version: 3;
  status: "selected_unit_verified" | "crate_verified";
};

export type AnnealRequest = string | { manifestPath: string; proofDir: string; select?: string };

export async function proveAnneal(request: AnnealRequest, options: {
  tenkei: string;
  wholeCrate?: boolean;
}): Promise<AnnealReceipt> {
  const args = typeof request === "string" ? ["prove", request]
    : ["prove", "--manifest-path", request.manifestPath, "--proof-dir", request.proofDir];
  const selected = typeof request === "object" ? request.select : undefined;
  if (selected !== undefined) {
    if (!selected.trim() || options.wholeCrate) throw new Error("Expected either a function selection or crate scope");
    args.push("--select", selected);
  }
  if (options.wholeCrate) args.push("--crate");
  const { stdout } = await exec(options.tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const result = JSON.parse(stdout);
  if (result?.schema_version !== 3 || !Array.isArray(result.taint_reasons)
    || result.taint_reasons.length !== 0 || (result.status !== "crate_verified"
      && (options.wholeCrate || result.status !== "selected_unit_verified"))) {
    throw new Error("Expected an untainted Anneal verification receipt for the requested scope");
  }
  if (selected !== undefined && (result.status !== "selected_unit_verified"
    || !Array.isArray(result.scope?.roots) || result.scope.roots.length !== 1 || result.scope.roots[0] !== selected)) {
    throw new Error("Anneal verified a different selection");
  }
  return result;
}
