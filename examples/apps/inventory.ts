import { DatabaseSync } from "node:sqlite";

export class Inventory {
  #db: DatabaseSync;

  constructor(file: string) {
    this.#db = new DatabaseSync(file);
    this.#db.exec("PRAGMA busy_timeout = 5000");
    this.#db.exec("CREATE TABLE IF NOT EXISTS orders (id TEXT PRIMARY KEY NOT NULL)");
  }

  order(id: string) {
    if (!id) throw new Error("Order ID is required");
    const { changes } = this.#db.prepare(
      "INSERT INTO orders SELECT ? WHERE (SELECT count(*) FROM orders) < 2 ON CONFLICT(id) DO NOTHING",
    ).run(id);
    if (changes) return "accepted";
    return this.#db.prepare("SELECT 1 FROM orders WHERE id = ?").get(id) ? "replayed" : "soldOut";
  }

  remaining() {
    const row = this.#db.prepare("SELECT 2 - count(*) AS remaining FROM orders").get();
    return Number(row?.remaining);
  }

  close() {
    this.#db.close();
  }
}
