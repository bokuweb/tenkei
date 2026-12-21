import { cases } from "./subjects.mjs";

// Keep the original cross-project benchmark's denominator fixed.
export const queueCases = {
  ...cases,
  timeout: {
    expected: { rejected: true, started: ["valid"] },
    async run({ Queue }) {
      const queue = new Queue({ concurrency: 1 });
      const started = [];
      let rejected = false;
      try {
        await queue.add(async () => { started.push("invalid"); }, { timeout: 0 });
      } catch (error) {
        if (!(error instanceof TypeError) || !error.message.includes("timeout")) throw error;
        rejected = true;
      }
      await queue.add(async () => { started.push("valid"); }, { timeout: 1000 });
      await queue.onIdle();
      return { rejected, started };
    },
  },
};
