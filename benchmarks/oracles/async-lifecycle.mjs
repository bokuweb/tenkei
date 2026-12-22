const file = "history-cases/async-lifecycle.test.mjs";
const packages = ["node_modules/queueold", "node_modules/queuefixed"];
export const lifecycle = [
  { id: "reentrant", cases: [[1, 9], [9, 1], [5, 5], [1, 2, 3]] },
  { id: "drained", cases: [[1], [9], [1, 9], [9, 1]] },
  { id: "aborted", cases: [[1], [9], [1, 9], [9, 1]] },
].map(subject => ({ file, packages, ...subject }));
