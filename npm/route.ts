export type OracleRoute = "case" | "calibration" | "fixed history" | "fixed seed" | "random seed";

declare global {
  var __oracleRoute: ((route: OracleRoute) => void) | undefined;
}

const fixed = Symbol.for("tenkei.fixed-seed");

export function oracleFixedSeed<T extends object = object>(seed: number, parameters?: T) {
  return { ...parameters as T, seed, [fixed]: seed };
}

export function oracleRouteOf(parameters: { seed?: number; path?: string; [fixed]?: number }): OracleRoute {
  const { seed, path } = parameters;
  if (seed === undefined) return "random seed";
  if (path !== undefined) return "fixed history";
  return parameters[fixed] === seed ? "fixed seed" : "random seed";
}

export function oracleRoute(route: OracleRoute): void {
  globalThis.__oracleRoute?.(route);
}
