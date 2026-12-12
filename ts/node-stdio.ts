export type RequestOrigin = { stack?: string };

export function stdioAsyncIds(): Set<number> {
  const ids = new Set<number>();
  for (const stream of [process.stdout, process.stderr]) {
    const handle = (stream as { _handle?: { getAsyncId?(): unknown } })._handle;
    const id = handle?.getAsyncId?.();
    if (typeof id === "number") ids.add(id);
  }
  return ids;
}

export function isConsoleForwarding(origin: RequestOrigin | undefined): boolean {
  try {
    return typeof origin?.stack === "string"
      && /\bnode:internal\/console\/constructor:\d+:\d+\)?\s*$/m.test(origin.stack);
  } catch {
    return false;
  }
}
