import fc from "fast-check";

const histories = fc.record({
  capacity: fc.integer({ min: 1, max: 3 }),
  clear: fc.boolean(),
  jobs: fc.array(fc.constantFrom("ok", "throw", "reject", "read"), { minLength: 1, maxLength: 8 }),
});

const delayedHistories = fc.record({
  capacity: fc.integer({ min: 1, max: 3 }),
  clear: fc.boolean(),
  delay: fc.integer({ min: 2, max: 6 }),
  jobs: fc.array(fc.constantFrom("ok", "reject"), { minLength: 1, maxLength: 4 }),
}).map(h => ({ ...h, jobs: [...h.jobs, "read"] }));

const producerHistories = fc.tuple(delayedHistories, fc.integer({ min: 2, max: 5 }))
  .map(([history, gap]) => ({ ...history, gap }));

export const profiles = {
  burst: { histories, baseline: "result" },
  delayed: { histories: delayedHistories, baseline: "early" },
  producers: { histories: producerHistories, baseline: "early", gap: true },
  budget: { histories: producerHistories, baseline: "early", gap: true, dual: true, budgets: [4, 8, 12] },
  dual: { histories: producerHistories, baseline: "early", gap: true, dual: true },
};

export function model({ capacity, clear, jobs }) {
  const read = jobs.indexOf("read");
  const admitted = read < 0 ? jobs : jobs.slice(0, clear ? Math.min(capacity, read) : read);
  const result = read >= 0 ? "read" : admitted.some(job => job !== "ok") ? "job" : "ok";
  return { result, started: admitted.map((_, i) => i), active: 0, pending: 0, unhandled: [] };
}
