export type ProofFeatures = { features?: string[]; noDefaultFeatures?: boolean };

export function featureArgs(config: ProofFeatures) {
  const args = config.noDefaultFeatures ? ["--no-default-features"] : [];
  for (const feature of config.features ?? []) {
    if (!feature || /[,\s]/.test(feature) || feature.startsWith("-")) throw new Error("Expected a Cargo feature name");
    args.push("--features", feature);
  }
  return args;
}
