export function copySamples({ nodes, samples, timeDeltas }, upstream) {
  const frames = new Map(nodes.map(node => [node.id, node]));
  const initial = new Set();
  const restarts = new Set();
  const replacements = new Set();
  const readers = new Set();
  function include(id, group) {
    if (group.has(id)) return;
    group.add(id);
    for (const child of frames.get(id).children ?? []) {
      if (group === initial && frames.get(child).callFrame.functionName === "historyCopier") include(child, restarts);
      include(child, group);
    }
  }
  for (const { id, callFrame } of nodes) {
    if (!callFrame.url.endsWith("/laws.js")) continue;
    if (callFrame.functionName === "historyCopier") include(id, initial);
    if (callFrame.functionName === "replaceAt") include(id, replacements);
    if (["copyPlan", "copy", "copyRow", "copyRows"].includes(callFrame.functionName)) include(id, readers);
  }
  let initialHits = 0;
  let restartHits = 0;
  let replacementHits = 0;
  let readerHits = 0;
  let totalHits = 0;
  for (const { id, hitCount } of nodes) {
    totalHits += hitCount;
    if (initial.has(id)) {
      initialHits += hitCount;
      if (restarts.has(id)) restartHits += hitCount;
      if (replacements.has(id)) replacementHits += hitCount;
    } else if (readers.has(id)) readerHits += hitCount;
  }
  const totals = { totalHits, zeroDeltas: timeDeltas.filter(delta => delta === 0).length };
  if (upstream) return { ...totals, initialHits: null, restartHits: null, replacementHits: null, readerHits: null, initialSamples: null, readerSamples: null };
  return {
    ...totals, initialHits, restartHits, replacementHits, readerHits,
    initialSamples: samples.filter(id => initial.has(id)).length,
    readerSamples: samples.filter(id => readers.has(id) && !initial.has(id)).length,
  };
}
