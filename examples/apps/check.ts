import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { pathToFileURL } from "node:url";
import { replay } from "../../ts/index.ts";
import type { Driver, Json, Mismatch, OracleBindings } from "../../ts/index.ts";
import { OptimisticTask } from "./tasks.ts";
import { Approval } from "./approval.ts";
import { SharedTitle, type Edit } from "./editor.ts";
import { BookingSlot } from "./booking.ts";

const wasm = resolve(process.env.CARGO_TARGET_DIR ?? "target", "tenkei-wasm");
const bindings: OracleBindings & { default(input: { module_or_path: Uint8Array }): Promise<unknown> } =
  await import(pathToFileURL(join(wasm, "tenkei.js")).href);
await bindings.default({ module_or_path: readFileSync(join(wasm, "tenkei_bg.wasm")) });

function record(raw: Json) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("Expected command record");
  return raw;
}

function text(value: Json | undefined) {
  if (typeof value !== "string") throw new Error("Expected text");
  return value;
}

type Run = (driver: Driver) => ReturnType<typeof replay>;

async function check(
  law: string,
  failure: Omit<Mismatch, "law">,
  exercise: (fault: boolean, run: Run, dir: string) => ReturnType<typeof replay>,
) {
  const dir = mkdtempSync(join(tmpdir(), "tenkei-app-"));
  try {
    const [app, test] = law.split(".");
    const file = join(dir, "trace.json");
    execFileSync("node_modules/.bin/quint", [
      "test", `examples/apps/${app}.qnt`, `--match=^${test}Test$`, "--seed=1", `--out-itf=${file}`,
    ]);
    const source = readFileSync(file, "utf8");
    const run: Run = driver => replay(bindings, law, source, driver);
    const actual = await exercise(false, run, dir);
    assert.deepEqual(actual.mismatch, null, law);
    const injected = await exercise(true, run, dir);
    assert.deepEqual(injected.mismatch, { law, ...failure }, law);
    console.log(`${law} passed and detected the fault at step ${failure.step} ${failure.path}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

await check("inventory.order", { step: 3, path: "/remaining", expected: 1, actual: 0 },
  async (fault, run, dir) => {
    const file = join(dir, `orders-${fault}.sqlite`);
    let attempt = 0;
    return run(raw => {
      const { kind, id } = record(raw);
      const args = ["examples/apps/order.ts", file];
      if (kind === "order") args.push(fault ? String(++attempt) : text(id));
      else assert.equal(kind, "open");
      return JSON.parse(execFileSync(process.execPath, args, { encoding: "utf8", timeout: 10_000 }));
    });
  });

const runOrder = promisify(execFile);

await check("contention.capacity", { step: 1, path: "/accepted", expected: 2, actual: 3 },
  async (fault, run, dir) => {
    const file = join(dir, `contention-${fault}.sqlite`);
    async function order(database: string, id?: string) {
      const args = ["examples/apps/order.ts", database];
      if (id !== undefined) args.push(id);
      const { stdout } = await runOrder(process.execPath, args, { timeout: 10_000 });
      return JSON.parse(stdout);
    }
    return run(async raw => {
      const { kind, ids } = record(raw);
      assert.ok(kind === "order" || kind === "open");
      assert.ok(Array.isArray(ids));
      const replies = await Promise.all(ids.map((id, index) =>
        order(fault ? `${file}-${index}` : file, text(id))));
      const count = (status: string) => replies.filter(reply => reply.status === status).length;
      return {
        accepted: count("accepted"), soldOut: count("soldOut"), replayed: count("replayed"),
        remaining: (await order(file)).remaining,
      };
    });
  });

for (const [test, winner, loser] of [["first", "A", "B"], ["second", "B", "A"]] as const) {
  await check(`booking.${test}`, { step: 4, path: "/owner", expected: winner, actual: loser },
    async (fault, run) => {
      const slot = new BookingSlot();
      const pending = new Map<string, { release(): void; reply: Promise<string>; service: BookingSlot }>();
      const result = await run(async raw => {
        const cmd = record(raw);
        const guest = text(cmd.guest);
        switch (cmd.kind) {
          case "open": return { status: "ready", owner: slot.owner };
          case "request": {
            let release!: () => void;
            const gate = new Promise<void>(resolve => { release = resolve; });
            const service = fault ? new BookingSlot() : slot;
            const reply = service.reserve(guest, gate);
            pending.set(guest, { release, reply, service });
            return { status: "pending", owner: service.owner };
          }
          case "authorize": {
            const request = pending.get(guest);
            assert.ok(request);
            pending.delete(guest);
            request.release();
            return { status: await request.reply, owner: request.service.owner };
          }
          case "cancel": return { status: slot.cancel(guest), owner: slot.owner };
          default: throw new Error("Unknown booking command");
        }
      });
      assert.equal(pending.size, 0);
      return result;
    });
}

await check("editor.merge", { step: 4, path: "/right", expected: "Beta", actual: "Alpha" },
  async (fault, run) => {
    const left = new SharedTitle(1);
    const right = new SharedTitle(2);
    const edits = new Map<number, Edit>();
    return run(raw => {
      const { kind, client, id, title } = record(raw);
      if (kind !== "open") {
        assert.ok(client === 1 || client === 2);
        assert.ok(typeof id === "number");
        const doc = client === 1 ? left : right;
        if (kind === "write") {
          edits.set(id, doc.write(text(title)));
        } else {
          assert.equal(kind, "deliver");
          const patch = edits.get(id);
          assert.ok(patch);
          if (fault) doc.write(patch.title);
          else doc.receive(patch);
        }
      }
      return { left: left.title, right: right.title };
    });
  });

await check("tasks.rollback", { step: 3, path: "/title", expected: "Publish", actual: "Review" },
  async (fault, run) => {
    const task = new OptimisticTask("Draft");
    let latest = 0;
    return run(raw => {
      const { kind, id, title } = record(raw);
      assert.ok(typeof id === "number");
      if (kind === "rename") {
        latest = task.rename(text(title));
        assert.equal(latest, id);
      } else if (kind === "accept" || kind === "reject") {
        task.settle(fault ? latest : id, kind === "accept");
      } else {
        assert.equal(kind, "open");
      }
      return task.view();
    });
  });

await check("approval.separation", { step: 3, path: "/events", expected: 1, actual: 2 },
  async (fault, run) => {
    const approval = new Approval("author", ["author", "manager"]);
    return run(raw => {
      const { kind, actor } = record(raw);
      if (kind === "open") return approval.view();
      assert.ok(kind === "approve" || kind === "submit");
      const identity = fault && kind === "approve" ? "manager" : text(actor);
      return approval.apply(kind, identity);
    });
  });
