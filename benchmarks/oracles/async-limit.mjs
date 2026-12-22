export const file = "history-cases/async-limit.test.mjs";
export const id = "async-limit";
export const packages = ["node_modules/limitA", "node_modules/limitB"];

const threeJobOrders = [];
for (const a of [1, 2, 3]) {
  for (const b of [1, 2, 3]) {
    for (const c of [1, 2, 3]) {
      if (new Set([a, b, c]).size === Math.max(a, b, c)) {
        threeJobOrders.push([[a, "ok"], [b, "reject"], [c, "ok"]]);
      }
    }
  }
}

export const cases = [
  [[5, "ok"]],
  [[5, "reject"]],
  [[2, "ok"], [8, "ok"]],
  [[2, "ok"], [8, "reject"]],
  [[8, "ok"], [2, "reject"]],
  [[8, "reject"], [2, "reject"], [5, "ok"]],
  ...threeJobOrders,
].map(input => Object.freeze(input.map(Object.freeze)));
