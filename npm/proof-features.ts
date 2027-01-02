export type ProofFeatures = { features?: string[]; noDefaultFeatures?: boolean };

export function featureArgs(config: ProofFeatures) {
  if (config.features !== undefined && !Array.isArray(config.features)) {
    throw new Error("Expected an array of Cargo feature names");
  }
  if (config.noDefaultFeatures !== undefined && typeof config.noDefaultFeatures !== "boolean") {
    throw new Error("Expected a boolean for noDefaultFeatures");
  }
  const args = config.noDefaultFeatures ? ["--no-default-features"] : [];
  for (const feature of config.features ?? []) {
    if (typeof feature !== "string" || !feature || /[,\s]/.test(feature) || feature.startsWith("-")) throw new Error("Expected a Cargo feature name");
    args.push("--features", feature);
  }
  return args;
}
