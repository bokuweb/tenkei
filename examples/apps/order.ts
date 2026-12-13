import { Inventory } from "./inventory.ts";

const [file, id, ...extra] = process.argv.slice(2);
if (!file || extra.length) throw new Error("Usage: node examples/apps/order.ts <database> [order-id]");

const store = new Inventory(file);
try {
  const status = id === undefined ? "ready" : store.order(id);
  console.log(JSON.stringify({ status, remaining: store.remaining() }));
} finally {
  store.close();
}
