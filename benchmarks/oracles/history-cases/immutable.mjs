import fc from "fast-check";

// Fill the first fixed window, then submit one more job after a random
// delay or one millisecond after the reset. The first job anchors time 0.
export function fixedWindowBurst({ interval, intervalCap }, boundary) {
  const arrival = fc.integer({ min: 1, max: interval - 1 });
  const delay = fc.integer({ min: 1, max: 2 * interval });
  return fc.tuple(...Array(intervalCap - 1).fill(arrival), delay).map(draws => {
    const first = [0, ...draws.slice(0, -1).toSorted((a, b) => a - b)];
    return [...first, boundary ? interval + 1 : first.at(-1) + draws.at(-1)];
  });
}

// Instant jobs, no competing work. Only the last job can be rate limited.
export function burstStarts({ interval, intervalCap }, arrivals) {
  return arrivals.map((at, i) => i < intervalCap ? at : Math.max(interval, at));
}
