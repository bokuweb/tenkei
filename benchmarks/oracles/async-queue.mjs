export const file = "history-cases/equal/async.test.mjs";
export const id = "async-window";
export const packages = ["node_modules/queuefixed", "history-cases/equal/node_modules/p-queue"];

export const cases = [
  [[0, 5], [99, 135], [100, 3]],
  [[0, 5], [99, 135], [101, 3]],
  [[0, 5], [100, 135], [100, 3]],
  [[0, 5], [100, 135], [101, 3]],
  [[0, 140], [99, 7], [100, 15]],
  [[0, 140], [99, 7], [101, 15]],
  [[0, 140], [100, 7], [100, 15]],
  [[0, 140], [100, 7], [101, 15]],
  [[0, 140], [99, 7], [200, 115], [201, 4]],
  [[0, 5], [100, 25], [199, 115], [200, 4]],
].map(input => Object.freeze(input.map(Object.freeze)));

export const reset = {
  file, id: "async-reset", packages: ["node_modules/queueold", "node_modules/queuefixed"],
  cases: [1, 2, 50, 95].flatMap(second => [101, 110].map(last =>
    [[0, 1], [second, 1], [last, 2]])),
};

export const laterFixes = [
  { id: "context", cases: [[5], [5, 2], [1, 1, 2]] },
  { id: "empty", cases: [[5], [2, 5], [5, 2, 1]] },
  { id: "saturated", cases: [[2, 5], [2, 5, 1], [5, 2, 1], [2, 2, 1]] },
  { id: "event-order", cases: [[1, 2], [0, 2], [3, 0], [0, 1, 0]] },
].map(subject => ({ file: "history-cases/equal/later.test.mjs", packages, ...subject }));
