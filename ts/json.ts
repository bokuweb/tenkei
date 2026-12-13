export function encodeObservation(_key: string, entry: unknown): unknown {
  if (entry === undefined || typeof entry === "function" || typeof entry === "symbol") {
    throw new Error("The driver returned a non-JSON observation");
  }
  if (typeof entry === "number" &&
      (!Number.isFinite(entry) || (Number.isInteger(entry) && !Number.isSafeInteger(entry)))) {
    throw new Error("The driver returned a number that JSON cannot preserve");
  }
  return entry;
}
