import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { Json } from "../ts/index.ts";

const exec = promisify(execFile);
export type AnnealReceipt = Record<string, Json> & {
  schema_version: 3;
  status: "selected_unit_verified" | "crate_verified";
};

export async function proveAnneal(request: string, options: {
  tenkei: string;
  wholeCrate?: boolean;
}): Promise<AnnealReceipt> {
  const args = ["prove", request];
  if (options.wholeCrate) args.push("--crate");
  const { stdout } = await exec(options.tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const result = JSON.parse(stdout);
  if (result?.schema_version !== 3 || !Array.isArray(result.taint_reasons)
    || result.taint_reasons.length !== 0 || (result.status !== "crate_verified"
      && (options.wholeCrate || result.status !== "selected_unit_verified"))) {
    throw new Error("Expected an untainted Anneal verification receipt for the requested scope");
  }
  return result;
}
