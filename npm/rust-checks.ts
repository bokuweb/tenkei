import { logEvidence } from "./law-evidence.ts";
import { proveAnneal, proveExpanded, type AnnealRequest, type ExpandedCheck } from "./anneal.ts";
import { verifyKani, type KaniCheck } from "./kani.ts";

export type RustChecks = {
  proof?: { request: AnnealRequest; tenkei: string; wholeCrate?: boolean };
  kani?: KaniCheck;
  expandedProof?: ExpandedCheck;
};

export async function runRustChecks(input: RustChecks) {
  // quintChecks also passes driver callbacks. Snapshot only the queued proof options.
  const { kani: harness, proof, expandedProof } = structuredClone({
    kani: input.kani, proof: input.proof, expandedProof: input.expandedProof,
  });
  const kani = harness && await verifyKani(harness);
  const receipt = proof && await proveAnneal(proof.request, proof);
  const expansion = expandedProof && await proveExpanded(expandedProof);
  const rustChecks = [];
  if (kani) {
    rustChecks.push({ backend: kani.backend, subject: kani.scope, status: kani.status, detail: kani.harness });
  }
  if (receipt) {
    rustChecks.push({
      backend: "anneal" as const, subject: "direct_request" as const, status: receipt.status, detail: JSON.stringify(receipt.scope),
    });
  }
  if (expansion) {
    const comparison = expansion.equivalence;
    if (comparison) {
      const observation = expansion.changed ? `change to ${expansion.changed}`
        : expansion.delta ? `delta ${expansion.delta}` : "return value";
      rustChecks.push({
        backend: comparison.backend, subject: comparison.scope, status: comparison.status,
        detail: `${expansion.function} ${observation} vs reconstructed decision`,
      });
    }
    rustChecks.push({
      backend: "anneal" as const, subject: expansion.proof_subject, status: expansion.receipt.status,
      detail: JSON.stringify(expansion.receipt.scope),
    });
  }
  for (const check of rustChecks) logEvidence({ kind: "rust", check });
  return { rustChecks, receipt, kani, expansion };
}
