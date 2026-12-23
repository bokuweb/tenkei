import { loadTenkei } from "./node-loader.ts";

export type OracleDeclarations = {
  oracleFile: boolean;
  entries: string[];
  problem?: string;
  /** `start` and `end` are string indices into the text. */
  calls: { start: number; end: number; list: "named" | "empty" | "missing" | "unknown" }[];
};

const wasm = await loadTenkei();

/** Reads a test file's `owns` declarations without running it. Throws when the file does not parse. */
export function declarationsOf(path: string, text: string): OracleDeclarations {
  return JSON.parse(wasm.readOracleDeclarations(path, text));
}
