const initial = { a: 1, b: null, c: 3, d: 4, e: 5, f: 6, g: 7 };
const inserted = { ...initial, b: 2 };
const keys = Object.keys(initial);

export const cases = {
  sweep: { bounds: keys.flatMap(start => keys.map(end => [start, end])) },
  reversed: { bounds: [["g", "a"]] },
  single: { bounds: [["g", "a"]] },
  forward: { bounds: [["a", "g"]] },
  empty: { bounds: [["c", "c"]] },
  overlap: { bounds: [["a", "c"]], final: inserted },
  after: { bounds: [["a", "c"]], snapshot: inserted, final: inserted },
  peer: { fixture: "redb-peer", bounds: [["a", "c"]], snapshot: inserted, final: inserted },
  local: { fixture: "redb-peer", bounds: [["a", "c"]], snapshot: inserted, final: inserted },
  concurrent: { fixture: "redb-peer", bounds: [["a", "c"]], final: inserted },
};

export function expectedScans(id, view) {
  const { bounds, snapshot = initial, final = initial } = cases[id];
  return bounds.map(([start, end]) => view === "final" ? final :
    Object.entries(snapshot).filter(([k, v]) => v !== null && start <= k && k < end));
}

export { initial };
