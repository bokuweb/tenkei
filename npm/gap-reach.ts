import fs from "node:fs";
import { inspect } from "node:util";

/** One line of the log. A number is a region of `instrumentOracleReach`, or -1 at the end of the module. */
export type Reached = number | ["condition", index: number, value: boolean] |
  /** Another operator gives a different result for operands that the run saw. */
  ["differs", index: number, operator: string] | ["operands", index: number, text: string];

// Loads before the code under test. A test can mock fs later, so keep the
// original function and a file it needs no other fs function to reach.
const { writeSync } = fs;
const log = fs.openSync(process.env.TENKEI_REACH!, "a");
const seen = new Set<string>();
function write(entry: Reached) {
  const line = JSON.stringify(entry) + "\n";
  if (seen.has(line)) return;
  seen.add(line);
  writeSync(log, line);
}

const regions = new Set<number>();
const values: Record<string, (a: any, b: any) => boolean> = {
  "===": (a, b) => a === b, "!==": (a, b) => a !== b,
  "<": (a, b) => a < b, "<=": (a, b) => a <= b, ">": (a, b) => a > b, ">=": (a, b) => a >= b,
};
/** Comparing an object again could run its code a second time. */
const primitive = (value: unknown) => value === null || !["object", "function"].includes(typeof value);
const text = (value: unknown) => primitive(value) ? inspect(value, { maxStringLength: 40 }) : Array.isArray(value) ? "an array" : "a" + (typeof value === "object" ? "n object" : " function");

type Comparison = { same: string[]; calls: number };
const comparisons = new Map<number, Comparison>();
const conditions = [new Set<number>(), new Set<number>()];

const define = (name: string, value: unknown) => Object.defineProperty(globalThis, name, { value });
define("__tenkeiReach", (index: number) => {
  if (regions.has(index)) return;
  regions.add(index);
  write(index);
});
define("__tenkeiCondition", (index: number, value: unknown) => {
  const seen = conditions[value ? 1 : 0];
  if (!seen.has(index)) write(["condition", index, !!value]);
  seen.add(index);
  return value;
});
define("__tenkeiCompare", (index: number, operator: string, a: unknown, b: unknown) => {
  const result = values[operator](a, b);
  let state = comparisons.get(index);
  if (!state) comparisons.set(index, state = { same: Object.keys(values).filter(other => other !== operator), calls: 0 });
  if (state.same.length) {
    const known = primitive(a) && primitive(b);
    state.same = state.same.filter(other => {
      if (known && values[other](a, b) === result) return true;
      write(["differs", index, other]);
      return false;
    });
  }
  if (state.calls++ < 20) write(["operands", index, text(a) + " and " + text(b)]);
  return result;
});
