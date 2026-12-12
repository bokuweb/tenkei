import { execFile } from "node:child_process";
import { promisify } from "node:util";

const exec = promisify(execFile);

export type KaniCheck = { tenkei: string; source: string; harness: string };
export type KaniResult = { backend: "kani"; status: "verified"; harness: string };

export async function verifyKani(check: KaniCheck): Promise<KaniResult> {
  const { stdout } = await exec(check.tenkei, ["kani", check.source, "--harness", check.harness], {
    maxBuffer: 16 * 1024 * 1024,
  });
  const result = JSON.parse(stdout);
  if (result?.backend !== "kani" || result.status !== "verified" || result.harness !== check.harness) {
    throw new Error("Kani did not verify the requested harness");
  }
  return result;
}
