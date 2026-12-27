import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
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

function scopeNames(value: unknown = []): string[] {
  if (!Array.isArray(value) || value.some(name => typeof name !== "string" || !name.trim())) {
    throw new Error("Invalid Anneal scope names");
  }
  return [...value].sort();
}

// Anneal serializes sets in sorted order. Argument order within an instance matters.
export function proofScope(scope: Record<string, unknown>) {
  const stubs = scopeNames(scope?.assumed_stubs);
  if (scope?.kind === "crate" && scope.roots === undefined && scope.instantiations === undefined) {
    return { kind: scope.kind, excluded: scopeNames(scope.excluded_traits), stubs } as const;
  }
  if (scope?.kind !== "selected_unit" || !Array.isArray(scope.roots) || scope.excluded_traits !== undefined) {
    throw new Error("Invalid Anneal proof scope");
  }
  const roots = scopeNames(scope.roots);
  const { instantiations = [] } = scope;
  if (!Array.isArray(instantiations) || !(roots.length || instantiations.length)) {
    throw new Error("Invalid Anneal selection");
  }
  const instances = instantiations.map(item => {
    if (typeof item?.path !== "string" || !item.path.trim() || !Array.isArray(item.args) || !item.args.length
      || item.args.some((arg: unknown) => typeof arg !== "string" || !arg.trim())) {
      throw new Error("Invalid Anneal selection");
    }
    return JSON.stringify([item.path, item.args]);
  }).sort();
  return { kind: scope.kind, roots, instances, stubs } as const;
}

export async function proveAnneal(input: AnnealRequest, { tenkei, wholeCrate }: {
  tenkei: string;
  wholeCrate?: boolean;
}): Promise<AnnealReceipt> {
  const request = structuredClone(input);
  const args = typeof request === "string" ? ["prove", request]
    : ["prove", "--manifest-path", request.manifestPath, "--proof-dir", request.proofDir];
  const features = typeof request === "string" ? [] : request.features ?? [];
  const noDefaults = typeof request !== "string" && request.noDefaultFeatures;
  if (typeof request !== "string") args.push(...featureArgs(request));
  const roots = typeof request === "string" ? [] : list(request.select);
  const generic = typeof request === "string" ? [] : list(request.instantiate);
  const excluded = typeof request === "string" ? [] : list(request.excludeTrait);
  const selected = roots.length + generic.length > 0;
  if (excluded.length && (selected || wholeCrate)) {
    throw new Error("Trait exclusions conflict with wholeCrate and function selection");
  }
  const expected = proofScope(typeof request === "string"
    ? JSON.parse(await readFile(request, "utf8"))?.scope
    : selected ? { kind: "selected_unit", roots, instantiations: generic }
      : { kind: "crate", excluded_traits: excluded });
  if (wholeCrate && (expected.kind !== "crate" || expected.excluded.length || expected.stubs.length)) {
    throw new Error("Expected whole crate scope without exclusions or assumed stubs");
  }
  for (const root of roots) args.push("--select", root);
  for (const trait of excluded) args.push("--exclude-trait", trait);
  for (const instance of generic) args.push("--instantiate", JSON.stringify(instance));
  if (wholeCrate) args.push("--crate");
  const { stdout } = await exec(tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const result = JSON.parse(stdout);
  if (result?.schema_version !== 3 || !Array.isArray(result.taint_reasons)
    || result.taint_reasons.length !== 0 || result.status !== expected.kind + "_verified") {
    throw new Error("Expected an untainted Anneal verification receipt for the requested scope");
  }
  const actual = proofScope(result.scope);
  if (!isDeepStrictEqual(actual.stubs, expected.stubs)
    || !isDeepStrictEqual(scopeNames(result.configuration?.assumed_stubs), expected.stubs)) {
    throw new Error("Anneal verified different assumed stubs");
  }
  if (!isDeepStrictEqual(actual, expected)) {
    throw new Error(expected.kind === "crate" ? "Anneal verified a different crate scope" : "Anneal verified a different selection");
  }
  if (features.length || noDefaults) {
    const cfg = result.configuration?.cfg;
    if (!Array.isArray(cfg) || features.some(name => !cfg.includes(`feature="${name}"`))
      || (noDefaults && !features.length && cfg.length)) {
      throw new Error("Anneal verified a different feature configuration");
    }
  }
  return result;
}

export type ExpandedCheck = ProofFeatures & {
  tenkei: string;
  manifestPath: string;
  proofDir: string;
  function: string;
  inlineScalar?: boolean;
  synthesize?: boolean;
  predicates?: string[];
  changed?: string;
  delta?: string;
  nonzero?: boolean;
};

export type ExpandedProof = {
  kind: "expanded_function";
  proof_subject: "isolated_function" | "reconstructed_decision";
  function: string;
  definition?: string;
  toolchain: string;
  target: string;
  features: string[];
  no_default_features: boolean;
  source: string;
  mir: string;
  selected_item?: string;
  specialized_mir?: string;
  inline_scalar?: true;
  synthesis?: { backend: "kani"; harness: string; inputs: string[]; prefixes: string[]; outcomes: boolean[] };
  changed?: string;
  delta?: string;
  nonzero?: true;
  callees?: Record<string, string>;
  specializations?: Record<string, string>;
  expanded_source?: string;
  isolated_mir?: string;
  equivalence?: { backend: "kani"; scope: "bounded_comparison"; status: "verified"; harness: string };
  receipt: AnnealReceipt;
};

function completePartition(prefixes: unknown, width: number): prefixes is string[] {
  if (!Array.isArray(prefixes) || prefixes.length > 128) return false;
  const pending = [""];
  for (const prefix of prefixes) {
    if (typeof prefix !== "string" || prefix.length > width || (width <= 7 && prefix.length !== width)) return false;
    let next = pending.pop();
    if (next === undefined) return false;
    while (next !== prefix) {
      if (!prefix.startsWith(next + "0")) return false;
      pending.push(next + "1");
      next += "0";
    }
  }
  return pending.length === 0;
}

// src/expanded.rs writes one temporary crate with no requested stubs.
function matchesExpandedSource(receipt: AnnealReceipt, source: string, target: string) {
  const { configuration, scope, sources } = receipt;
  if (!configuration || typeof configuration !== "object" || Array.isArray(configuration)
    || !scope || typeof scope !== "object" || Array.isArray(scope)
    || !Array.isArray(sources) || sources.length !== 1) return false;
  const [file] = sources;
  return configuration.crate_name === "subject" && configuration.crate_root === "src/lib.rs"
    && configuration.edition === "2021" && configuration.target === target
    && [configuration, scope].every(section =>
      section.assumed_stubs === undefined || isDeepStrictEqual(section.assumed_stubs, []))
    && file !== null && typeof file === "object" && !Array.isArray(file)
    && file.relative_path === configuration.crate_root
    && file.sha256 === createHash("sha256").update(source).digest("hex");
}

export async function proveExpanded(input: ExpandedCheck): Promise<ExpandedProof> {
  const check = structuredClone(input);
  const args = ["prove-expanded", "--manifest-path", check.manifestPath, "--proof-dir", check.proofDir,
    "--function", check.function, ...featureArgs(check)];
  if (check.inlineScalar) args.push("--inline-scalar");
  if (check.synthesize) args.push("--synthesize");
  for (const predicate of check.predicates ?? []) args.push("--predicate", predicate);
  if (check.changed !== undefined) args.push("--changed", check.changed);
  if (check.delta !== undefined) args.push("--delta", check.delta);
  if (check.nonzero) args.push("--nonzero");
  const { stdout } = await exec(check.tenkei, args, { maxBuffer: 16 * 1024 * 1024 });
  const report = JSON.parse(stdout);
  const definition = report?.definition === undefined ? check.function : report.definition;
  if (typeof definition !== "string"
    || !definition.split("::").every((part: string) => /^(?:r#)?[_\p{ID_Start}]\p{ID_Continue}*$/u.test(part))) {
    throw new Error("Invalid expanded function definition");
  }
  const [entry] = check.function.split("::<", 1);
  const compare = check.inlineScalar || check.synthesize;
  const name = (compare ? entry : definition).split("::").at(-1);
  const call = entry === check.function ? `original::${entry}(` : `same_item(::original::${check.function},`;
  const table = report?.synthesis;
  const receipt = report?.receipt;
  if (report?.kind !== "expanded_function" || report.function !== check.function
    || report.proof_subject !== (compare ? "reconstructed_decision" : "isolated_function")
    || (!compare && report.equivalence !== undefined)
    || (entry !== check.function && (!compare || typeof report.specialized_mir !== "string"
      || !report.specialized_mir.startsWith(`fn ${definition}(`)
      || typeof report.selected_item !== "string"
      || !report.selected_item.includes(`::${definition.split("::").at(-1)}::<`)))
    || report.changed !== check.changed || report.delta !== check.delta
    || report.nonzero !== (check.nonzero ? true : undefined)
    || report.inline_scalar !== (check.inlineScalar ? true : undefined)
    || (check.synthesize ? (table?.backend !== "kani" || typeof table.harness !== "string" || !table.harness.includes(call)
      || !Array.isArray(table.inputs) || !table.inputs.every((x: unknown) => typeof x === "string")
      || (check.predicates?.length && !isDeepStrictEqual(table.inputs, check.predicates))
      || !completePartition(table.prefixes, table.inputs.length)
      || !Array.isArray(table.outcomes) || table.outcomes.length !== table.prefixes.length
      || !table.outcomes.every((x: unknown) => typeof x === "boolean")) : table !== undefined)
    || (compare && (typeof report.expanded_source !== "string" || !report.expanded_source
      || report.equivalence?.backend !== "kani" || report.equivalence.scope !== "bounded_comparison"
      || report.equivalence.status !== "verified"
      || typeof report.equivalence.harness !== "string" || !report.equivalence.harness.includes(call)
      || typeof report.isolated_mir !== "string" || !report.isolated_mir.startsWith(`fn ${name}(`)))
    || report.target !== "x86_64-unknown-linux-gnu" || report.toolchain !== "nightly-2026-08-21"
    || !isDeepStrictEqual(report.features, check.features ?? [])
    || report.no_default_features !== Boolean(check.noDefaultFeatures)
    || typeof report.source !== "string" || !report.source || typeof report.mir !== "string"
    || !report.mir.startsWith(`fn ${definition}(`) || receipt?.schema_version !== 3
    || receipt.status !== "selected_unit_verified" || !isDeepStrictEqual(receipt.taint_reasons, [])
    || !matchesExpandedSource(receipt, report.source, report.target)
    || receipt.scope?.kind !== "selected_unit" || !isDeepStrictEqual(receipt.scope.roots, [name])
    || !isDeepStrictEqual(receipt.scope.instantiations ?? [], [])) {
    throw new Error("Expected an untainted proof of the requested expanded function");
  }
  return report;
}
