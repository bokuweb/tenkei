import assert from "node:assert/strict";
import { test } from "node:test";
import { oracleProperty, pass, type OraclePropertyOptions } from "../../npm/laws.ts";

const law = { statement: "Readers agree on the initial request", authority: "snapshot", limits: "one batch" };

function execute<H, E>(options: OraclePropertyOptions<H, E>) {
  let run!: () => Promise<void>;
  oracleProperty(options, (_, body) => { run = body; });
  return run();
}

test("a driver can change the source while each reader sees its original snapshot", async () => {
  const source = [{ item: { quantity: 1 } }];
  const quantities: number[] = [];
  await execute<typeof source, number>({
    id: "snapshot.mutation", law, histories: [source, source],
    async driver(rows) {
      const quantity = rows[0].item.quantity;
      quantities.push(quantity);
      rows[0].item.quantity = -1;
      await Promise.resolve();
      assert.equal(source[0].item.quantity, quantity);
      source[0].item.quantity = 99;
    },
    model(rows) {
      const quantity = rows[0].item.quantity;
      rows[0].item.quantity = -2;
      return quantity;
    },
    check(rows, _, expected) {
      assert.equal(expected, quantities.at(-1));
      assert.equal(rows[0].item.quantity, expected);
      rows[0].item.quantity = -3;
      return pass;
    },
    reached(rows) {
      assert.equal(rows[0].item.quantity, quantities.at(-1));
      source[0].item.quantity = quantities.length === 1 ? 1 : 2;
      return [];
    },
  });
  assert.deepEqual(quantities, [1, 1, 2]);
});

test("snapshot reads accessors once per execution and ignores symbol keys and hidden array methods", async () => {
  let reads = 0;
  const hidden = () => { throw new Error("hidden property read"); };
  const row = { get amount() { reads++; return 2; } };
  const inputs = [[row], [{ amount: 2, [Symbol("metadata")]: hidden }], [{ amount: 2 }]];
  for (const name of ["map", "slice", "constructor"]) Object.defineProperty(inputs[2], name, { get: hidden });
  let checks = 0;
  await execute<{ amount: number }[], number>({
    id: "snapshot.accessors", law, histories: inputs,
    driver(rows) { rows[0].amount = 0; },
    model: rows => rows[0].amount,
    check(rows, _, expected) {
      checks++;
      assert.deepEqual(rows, [{ amount: 2 }]);
      assert.equal(expected, 2);
      return pass;
    },
  });
  assert.equal(checks, 4);
  assert.equal(reads, 2);
});

test("replaying the same array rechecks changed fields and replacement children", async () => {
  const tag = Symbol("metadata");
  const child = { n: 1 };
  const source = [{ child }];
  const seen: unknown[] = [];
  let reads = 0;
  await execute<typeof source, void>({
    id: "snapshot.revalidate", law, histories: [source, source, source, source],
    driver() {}, model() {},
    check(rows) {
      seen.push(rows[0].child);
      switch (seen.length) {
        case 2:
          Object.defineProperty(child, tag, {
            enumerable: true, configurable: true, get() { assert.fail("read symbol"); },
          });
          child.n = 2;
          break;
        case 3:
          Reflect.deleteProperty(child, tag);
          source[0].child = Object.setPrototypeOf(new Date(123), Object.prototype);
          break;
        case 4:
          source[0].child = { get n() { reads++; return 4; } };
      }
      return pass;
    },
  });
  assert.deepEqual(seen, [{ n: 1 }, { n: 1 }, { n: 2 }, new Date(123), { n: 4 }]);
  assert.equal(reads, 1);
});

test("returning to an array rebuilds aliases after a different input and a getter", async () => {
  const first = { n: 1 };
  const other = { n: 5 };
  const a = [{ child: first }, { child: first }];
  const b = [{ child: other }, { child: first }];
  const seen: number[][] = [];
  let reads = 0;
  await execute<typeof a, void>({
    id: "snapshot.return", law, histories: [a, b, a, a, a, a],
    driver(rows) { rows[0].child.n = 99; },
    model() {},
    check(rows) {
      rows[0].child.n++;
      seen.push(rows.map(row => row.child.n));
      if (seen.length === 3) a[1].child = other;
      if (seen.length === 5) a[1] = { get child() { reads++; return first; } };
      if (seen.length === 6) a[1] = { child: other };
      return pass;
    },
  });
  assert.deepEqual(seen, [[2, 2], [2, 2], [6, 1], [2, 5], [2, 5], [2, 2], [2, 5]]);
  assert.equal(reads, 1);
  assert.deepEqual([first.n, other.n], [1, 5]);
});

test("repeated snapshots notice late aliases, reordered rows and a shorter input", async () => {
  const first = { child: { n: 1 } };
  const last = { child: { n: 2 } };
  const source = [first, last];
  const seen: number[][] = [];
  await execute<typeof source, void>({
    id: "snapshot.order", law, histories: Array(9).fill(source),
    driver(rows) { rows[0].child.n = -1; },
    model() {},
    check(rows) {
      rows[0].child.n += 10;
      seen.push(rows.map(row => row.child.n));
      if (seen.length === 2) last.child = first.child;
      if (seen.length === 3) last.child = { n: 3 };
      if (seen.length === 5) source.reverse();
      if (seen.length === 7) source.pop();
      if (seen.length === 9) source.push(last);
      return pass;
    },
  });
  assert.deepEqual(seen, [
    [11, 2], [11, 2], [11, 11], [11, 3], [11, 3],
    [13, 1], [13, 1], [13], [13], [13, 13],
  ]);
  assert.equal(last.child.n, 3);
});

test("repeated object identities still pick up renamed and changed fields", async () => {
  const item = { n: 1 };
  const row: Record<string, unknown> = { item };
  const source = [row];
  const seen: unknown[] = [];
  let reads = 0;
  await execute<typeof source, void>({
    id: "snapshot.field-order", law, histories: [source, source, source],
    driver() {}, model() {},
    check(rows) {
      seen.push(rows[0]);
      if (seen.length === 2) {
        delete row.item;
        row.renamed = item;
        item.n = 2;
      }
      if (seen.length === 3) {
        Object.defineProperty(item, "n", { get() { reads++; return 3; } });
      }
      return pass;
    },
  });
  assert.deepEqual(seen, [{ item: { n: 1 } }, { item: { n: 1 } }, { renamed: { n: 2 } }, { renamed: { n: 3 } }]);
  assert.equal(reads, 1);
});

test("a replacement Date keeps its brand in a row or child", async () => {
  for (const nested of [false, true]) {
    const wrap = (value: object) => nested ? { value } : value;
    const source = [wrap({ n: 1 }), wrap({ n: 2 })];
    const seen: object[] = [];
    await execute<object[], void>({
      id: "snapshot.replacement." + nested, law, histories: [source, source, source],
      driver() {}, model() {},
      check(rows) {
        seen.push(rows[1]);
        if (seen.length === 2) source[1] = wrap({ n: 3 });
        if (seen.length === 3) source[1] = wrap(Object.setPrototypeOf(new Date(123), Object.prototype));
        return pass;
      },
    });
    assert.deepEqual(seen, [{ n: 2 }, { n: 2 }, { n: 3 }, new Date(123)].map(wrap));
  }
});

test("replacement children can become aliases of later or newly inserted children", async () => {
  const source = [1, 2, 3].map(n => ({ item: { n } }));
  const seen: number[][] = [];
  await execute<typeof source, void>({
    id: "snapshot.replacement-alias", law, histories: Array(6).fill(source),
    driver(rows) { rows[0].item.n = -1; },
    model() {},
    check(rows) {
      rows[0].item.n++;
      seen.push(rows.map(row => row.item.n));
      if (seen.length === 2) source[0].item = source[2].item;
      if (seen.length === 3) source[0].item = { n: 5 };
      if (seen.length === 5) source[0].item = source[1].item = { n: 8 };
      return pass;
    },
  });
  assert.deepEqual(seen, [[2, 2, 3], [2, 2, 3], [4, 2, 4], [6, 2, 3], [6, 2, 3], [9, 9, 3], [9, 9, 3]]);
  assert.deepEqual(source.map(row => row.item.n), [8, 8, 3]);
});

for (const change of ["row", "earlier field", "current field"] as const) {
  test(`sharing after replacements preserves earlier and later references (${change})`, async () => {
    const item = () => ({ n: 1 });
    const row = () => ({ a: item(), b: item(), c: item() });
    const source = Array.from({ length: 9 }, row);
    const observations: number[][] = [];
    await execute<typeof source, void>({
      id: "snapshot.shared." + change.replace(" ", "-"), law, histories: [source, source, source],
      driver(rows) { rows[6].b.n = -1; },
      model() {},
      check(rows) {
        rows[6].b.n += 10;
        rows[7].b.n += 20;
        observations.push([rows[6].b.n, rows[7].b.n, rows[7].c.n, rows[8].a.n, rows[8].b.n]);
        if (observations.length === 2) {
          for (let i = 0; i < 6; i++) source[i] = row();
          if (change === "row") source[7] = source[6];
          if (change === "earlier field") source[7].c = source[6].b;
          if (change === "current field") source[7].c = source[7].b;
          source[8].a = source[6].b;
          source[8].b = source[7].b;
        }
        return pass;
      },
    });
    const original = [11, 21, 1, 1, 1];
    const linked = change === "row" ? [31, 31, 1, 31, 31]
      : [11, 21, change === "earlier field" ? 11 : 21, 11, 21];
    assert.deepEqual(observations, [original, original, linked, linked]);
    assert.ok(source.every(r => r.a.n === 1 && r.b.n === 1 && r.c.n === 1));
  });
}

test("a getter after a newly shared child runs once and preserves the shared reference", async () => {
  const source = [1, 2, 3].map(n => ({ child: { n } }));
  let reads = 0;
  let checks = 0;
  await execute<typeof source, void>({
    id: "snapshot.shared.getter", law, histories: [source, source],
    driver(rows) { rows[0].child.n = -1; },
    model() {},
    check(rows) {
      if (++checks === 2) {
        source[1].child = source[0].child;
        Object.defineProperty(source[2], "child", { enumerable: true, get() {
          reads++;
          return source[0].child;
        } });
      } else if (checks === 3) {
        rows[1].child.n++;
        assert.deepEqual(rows.map(row => row.child.n), [2, 2, 2]);
      }
      return pass;
    },
  });
  assert.equal(checks, 3);
  assert.equal(reads, 1);
  assert.equal(source[0].child.n, 1);
});

test("a tail alias can coexist with another pair and outlive it", async () => {
  const source = Array.from({ length: 4 }, () => ({ n: 0 }));
  const [a, b, c, d] = source;
  source[3] = a;
  const seen: number[][] = [];
  await execute<typeof source, number[]>({
    id: "snapshot.tail.pairs", law, histories: [source, source, source],
    driver(rows) { rows[0].n = -1; },
    model: rows => rows.map(row => row.n),
    check(rows, _, expected) {
      assert.deepEqual(expected, [0, 0, 0, 0]);
      rows[0].n = 1;
      rows[1].n = 2;
      seen.push(rows.map(row => row.n));
      if (seen.length === 1) source[2] = b;
      if (seen.length === 2) source[2] = c;
      if (seen.length === 3) source[3] = d;
      return pass;
    },
  });
  assert.deepEqual(seen, [[1, 2, 0, 1], [1, 2, 2, 1], [1, 2, 0, 1], [1, 2, 0, 0]]);
  assert.deepEqual(source.map(row => row.n), [0, 0, 0, 0]);
});

for (const edits of [15, 16]) {
  test(`the last row can share a newly inserted row after ${edits} replacements`, async () => {
    const source = Array.from({ length: 20 }, () => ({ n: 1 }));
    const last = source[19];
    const seen: number[] = [];
    await execute<typeof source, number>({
      id: `snapshot.tail.${edits}`, law, histories: [source, source, source],
      driver(rows) { rows[0].n = -1; },
      model: rows => rows[19].n,
      check(rows, _, expected) {
        assert.equal(expected, 1);
        rows[0].n++;
        seen.push(rows[19].n);
        if (seen.length === 2) {
          for (let i = 0; i < edits; i++) source[i] = { n: 1 };
          source[19] = source[0];
        }
        if (seen.length === 3) source[19] = last;
        return pass;
      },
    });
    assert.deepEqual(seen, [1, 1, 2, 1]);
    assert.equal(source[0].n, 1);
  });
}

for (const remaining of [1, 16, 17]) {
  test(`sharing and separating a row with ${remaining} positions remaining preserves later writes`, async () => {
    const source = Array.from({ length: 20 }, () => ({ n: 1 }));
    const at = source.length - remaining;
    const original = source[at];
    const seen: number[][] = [];
    await execute<typeof source, void>({
      id: `snapshot.release.${remaining}`, law, histories: Array(5).fill(source),
      driver(rows) { rows[at].n = -1; },
      model() {},
      check(rows) {
        rows[at].n++;
        seen.push([rows[0].n, rows[1].n, rows[at].n]);
        if (seen.length === 2) source[at] = source[0];
        if (seen.length === 3) source[at] = original;
        if (seen.length === 4) source[at] = source[1];
        if (seen.length === 5) source[at] = { n: 3 };
        return pass;
      },
    });
    assert.deepEqual(seen, [[1, 1, 2], [1, 1, 2], [2, 1, 2], [1, 1, 2], [1, 2, 2], [1, 1, 4]]);
    assert.equal(original.n, 1);
    assert.equal(source[at].n, 3);
  });
}

test("a new child after sharing still receives the native Date check", async () => {
  const source: { item: object }[] = [{ item: {} }, { item: {} }];
  const seen: object[] = [];
  await execute<typeof source, void>({
    id: "snapshot.release.date", law, histories: [source, source, source],
    driver() {}, model() {},
    check(rows) {
      seen.push(rows[1].item);
      if (seen.length === 2) source[1].item = source[0].item;
      if (seen.length === 3) source[1].item = Object.setPrototypeOf(new Date(123), Object.prototype);
      return pass;
    },
  });
  assert.deepEqual(seen, [{}, {}, {}, new Date(123)]);
});

test("a child rotation followed by sharing keeps writes local to the current snapshot", async () => {
  const [a, b, c] = [1, 2, 3].map(n => ({ n }));
  const source = [{ child: a }, { child: b }, { child: c }];
  const observed: number[][] = [];
  await execute<typeof source, void>({
    id: "snapshot.rotate", law, histories: Array(5).fill(source),
    driver(rows) { rows[0].child.n = -1; },
    model() {},
    check(rows) {
      rows[0].child.n += 10;
      observed.push(rows.map(row => row.child.n));
      if (observed.length === 2) [source[0].child, source[1].child, source[2].child] = [b, c, a];
      if (observed.length === 3) source[0].child = a;
      if (observed.length === 4) source[2].child = b;
      return pass;
    },
  });
  assert.deepEqual(observed, [[11, 2, 3], [11, 2, 3], [12, 3, 1], [11, 3, 11], [11, 3, 2], [11, 3, 2]]);
  assert.deepEqual([a.n, b.n, c.n], [1, 2, 3]);
});

for (const count of [4, 16, 17, 18]) {
  test(`${count} replacements preserve aliases to earlier, later and newly inserted children`, async () => {
    const last = count - 1;
    for (let target = 0; target < count + 2; target++) {
      const source = Array.from({ length: count + 2 }, () => ({ child: { n: 1 } }));
      let checks = 0;
      const observations: number[][] = [];
      await execute<typeof source, void>({
        id: `snapshot.changes.${count}.${target}`, law, histories: [source, source, source],
        driver(rows) { rows[last].child.n = -1; },
        model() {},
        check(rows) {
          rows[last].child.n++;
          observations.push(rows.map(row => row.child.n));
          if (++checks === 2) {
            for (let i = 0; i < count; i++) source[i].child = { n: 1 };
            source[last].child = source[target].child;
          }
          return pass;
        },
      });
      const original = Array<number>(count + 2).fill(1);
      original[last] = 2;
      const changed = original.slice();
      changed[target] = 2;
      assert.deepEqual(observations, [original, original, changed, changed]);
      assert.ok(source.every(row => row.child.n === 1));
    }
  });
}

test("a fourth replacement with a changed prototype still preserves the Date brand", async () => {
  const source: object[] = [{}, {}, {}, {}];
  const seen: object[] = [];
  await execute<object[], void>({
    id: "snapshot.fourth-brand", law, histories: [source, source],
    driver() {}, model() {},
    check(rows) {
      seen.push(rows[3]);
      if (seen.length === 2) {
        source.splice(0, 4, {}, {}, {}, Object.setPrototypeOf(new Date(321), Object.prototype));
      }
      return pass;
    },
  });
  assert.deepEqual(seen, [{}, {}, new Date(321)]);
});

test("non-cloneable inputs fail before the driver without invoking proxy traps", async () => {
  const proxy = new Proxy({}, { ownKeys() { throw new Error("unexpected trap"); } });
  for (const [i, value] of [proxy, [proxy], [Symbol()], [{ bad: Symbol() }], [{ nested: { bad: () => 0 } }]].entries()) {
    let calls = 0;
    const result = execute<unknown, null>({
      id: "snapshot.invalid." + i, law, histories: [value],
      driver() { calls++; }, model: () => null, check: () => pass,
    });
    await assert.rejects(result, { name: "DataCloneError" });
    assert.equal(calls, 0);
  }
});

test("setter-only fields become writable data without calling the setter", async () => {
  const setter = { enumerable: true, set() { assert.fail("unexpected write"); } };
  const child = Object.defineProperty({ n: 1 }, "value", setter);
  const source = [Object.defineProperty({ child }, "__lookupGetter__", setter)];
  function verify(rows: Record<string, unknown>[]) {
    assert.deepEqual(rows, [{ child: { n: 1, value: undefined }, __lookupGetter__: undefined }]);
    Object.assign(rows[0], { __lookupGetter__: 2 });
    Object.assign(rows[0].child as object, { value: 3 });
  }
  await execute<Record<string, unknown>[], void>({
    id: "snapshot.setter", law, histories: [source],
    driver: verify, model: verify,
    check(rows) { verify(rows); return pass; },
  });
  assert.equal(Object.getOwnPropertyDescriptor(child, "value")?.set, setter.set);
});

test("fallback preserves built-in brands and reads a nested getter once per execution", async () => {
  const date = Object.setPrototypeOf(new Date(123), Object.prototype);
  const map = Object.setPrototypeOf(new Map([["key", "value"]]), Object.prototype);
  const source = [{ date }, { map }];
  let reads = 0;
  const child = { get amount() { reads++; return 1; } };
  await execute<unknown[], null>({
    id: "snapshot.brands", law, histories: [[{ child }], source],
    driver() {},
    model: () => null,
    check(rows) {
      if (rows.length === 1) assert.deepEqual(rows, [{ child: { amount: 1 } }]);
      else assert.deepEqual(rows, [{ date: new Date(123) }, { map: new Map([["key", "value"]]) }]);
      return pass;
    },
  });
  assert.equal(reads, 2);
});

test("an extra key cannot fill a missing array index", async () => {
  const source = Object.assign([1, , 3], { every: 7 });
  await execute<unknown[], null>({
    id: "snapshot.sparse", law, histories: [source],
    driver(rows) { rows[1] = 2; },
    model: () => null,
    check(rows) {
      assert.deepEqual(rows, source);
      assert.equal(Object.hasOwn(rows, 1), false);
      return pass;
    },
  });
});

test("each row keeps its own child keys across all readers", async () => {
  const source = [{ id: 1 }, { item: { n: 2 } }, { "": { n: 3 } }, { a: { n: 4 }, b: { n: 5 } }];
  const expected = structuredClone(source);
  function mutate(rows: typeof source) {
    assert.deepEqual(rows, expected);
    rows[1].item!.n++;
    rows[2][""]!.n++;
    rows[3].a!.n++;
    rows[3].b!.n++;
  }
  await execute<typeof source, void>({
    id: "snapshot.keys", law, histories: [source],
    driver: mutate, model: mutate,
    check(rows) { mutate(rows); return pass; },
    reached(rows) { assert.deepEqual(rows, expected); return []; },
  });
  assert.deepEqual(source, expected);
});

test("a getter after a child field is read only by the native snapshot", async () => {
  let reads = 0;
  const source = [{ item: { n: 1 }, get late() { reads++; return 2; } }];
  await execute<typeof source, number>({
    id: "snapshot.late", law, histories: [source],
    driver(rows) { rows[0].item.n++; },
    model: rows => rows[0].late,
    check(rows, _, value) {
      assert.deepEqual(rows, [{ item: { n: 1 }, late: 2 }]);
      assert.equal(value, 2);
      return pass;
    },
  });
  assert.equal(reads, 2);
});

test("reader aliases follow the original positions even after the source changes", async () => {
  const first = { n: 1 };
  const second = { n: 1 };
  const source = [first, second, second, first];
  function verify(rows: typeof source) {
    assert.notEqual(rows[0], rows[1]);
    assert.equal(rows[0], rows[3]);
    assert.equal(rows[1], rows[2]);
    assert.deepEqual(rows.map(row => row.n), [1, 1, 1, 1]);
    rows[0].n++;
    assert.deepEqual(rows.map(row => row.n), [2, 1, 1, 2]);
  }
  await execute<typeof source, void>({
    id: "snapshot.alias-source", law, histories: [source],
    driver(rows) {
      verify(rows);
      source.fill(first);
    },
    model: verify,
    check(rows) { verify(rows); return pass; },
    reached(rows) {
      verify(rows);
      source[1] = source[2] = second;
      return [];
    },
  });
  assert.equal(first.n, 1);
  assert.equal(second.n, 1);
});

test("repeated parents keep their children together within each reader", async () => {
  const parent = { item: { n: 1 }, backup: { n: 1 } };
  const other = structuredClone(parent);
  const source = [parent, other, parent, other];
  function verify(rows: typeof source) {
    assert.equal(rows[0], rows[2]);
    assert.equal(rows[1], rows[3]);
    assert.notEqual(rows[0], rows[1]);
    assert.notEqual(rows[0].item, parent.item);
    assert.notEqual(rows[1].backup, other.backup);
    rows[2].item.n++;
    rows[1].backup.n--;
    assert.deepEqual(rows.map(row => [row.item.n, row.backup.n]), [[2, 1], [1, 0], [2, 1], [1, 0]]);
  }
  await execute<typeof source, void>({
    id: "snapshot.repeated-parents", law, histories: [source],
    driver: verify, model: verify,
    check(rows) { verify(rows); return pass; },
    reached(rows) { verify(rows); return []; },
  });
  assert.equal(parent.item.n, 1);
  assert.equal(other.backup.n, 1);
});

test("a child shared across distinct parents retains its identity", async () => {
  const item = { n: 1 };
  const first = { item };
  const source = [first, first, { item }];
  function verify(rows: typeof source) {
    assert.equal(rows[0], rows[1]);
    assert.notEqual(rows[0], rows[2]);
    assert.equal(rows[1].item, rows[2].item);
    assert.notEqual(rows[2].item, item);
    rows[1].item.n++;
    assert.equal(rows[2].item.n, 2);
  }
  await execute<typeof source, void>({
    id: "snapshot.repeated-child", law, histories: [source],
    driver: verify, model: verify,
    check(rows) { verify(rows); return pass; },
    reached(rows) { verify(rows); return []; },
  });
  assert.equal(item.n, 1);
});

test("aliases across child keys stay local to each reader", async () => {
  const shared = { n: 1 };
  const separate = { n: 1 };
  const first = { item: shared, backup: shared };
  const source = [first, { item: separate, backup: shared }, first];
  function verify(rows: typeof source) {
    assert.equal(rows[0], rows[2]);
    assert.notEqual(rows[0], rows[1]);
    assert.equal(rows[0].item, rows[0].backup);
    assert.equal(rows[1].backup, rows[0].item);
    assert.notEqual(rows[1].item, rows[1].backup);
    rows[1].backup.n++;
    assert.deepEqual(rows.map(row => [row.item.n, row.backup.n]), [[2, 2], [1, 2], [2, 2]]);
  }
  await execute<typeof source, void>({
    id: "snapshot.child-keys", law, histories: [source],
    driver: verify, model: verify,
    check(rows) { verify(rows); return pass; },
    reached(rows) { verify(rows); return []; },
  });
  assert.equal(shared.n, 1);
  assert.equal(separate.n, 1);
});

test("all sharing patterns for six child fields preserve write visibility", async () => {
  const patterns: number[][] = [];
  function enumerate(prefix: number[]) {
    if (prefix.length === 6) {
      patterns.push(prefix);
      return;
    }
    for (let id = 0; id <= Math.max(...prefix) + 1; id++) enumerate([...prefix, id]);
  }
  enumerate([0]);
  assert.equal(patterns.length, 203);
  const histories = patterns.map((ids, pattern) => {
    const children = ids.map(() => ({ value: 0 }));
    return [0, 2, 4].map(i => ({ pattern, a: children[ids[i]], b: children[ids[i + 1]] }));
  });
  const checked = new Set<number>();
  function verify(rows: typeof histories[number]) {
    const pattern = rows[0].pattern;
    const ids = patterns[pattern];
    const fields = rows.flatMap(row => [row.a, row.b]);
    for (const field of fields) assert.equal(field.value, 0);
    for (let i = 0; i < fields.length; i++) {
      fields[i].value = 1;
      for (let j = 0; j < fields.length; j++) assert.equal(fields[j].value, Number(ids[i] === ids[j]));
      fields[i].value = 0;
    }
    fields[0].value = 2;
  }
  await execute<typeof histories[number], void>({
    id: "snapshot.child-partitions", law, histories,
    driver: verify, model: verify,
    check(rows) { verify(rows); checked.add(rows[0].pattern); return pass; },
    reached(rows) { verify(rows); return []; },
  });
  assert.equal(checked.size, patterns.length);
  for (const rows of histories) assert.ok(rows.every(row => !row.a.value && !row.b.value));
});

test("a shared third child keeps its original key across rows", async () => {
  const shared = { n: 1 };
  const first = { original: { n: 1 }, other: { n: 1 }, "": shared, duplicate: shared };
  const source = [first, { original: { n: 1 }, other: shared, "": { n: 1 }, duplicate: first.original }, first];
  function verify(rows: typeof source) {
    assert.equal(rows[0], rows[2]);
    assert.equal(rows[0].original, rows[1].duplicate);
    assert.equal(rows[0][""], rows[1].other);
    assert.equal(rows[0].duplicate, rows[1].other);
    rows[1].other.n++;
    assert.deepEqual(rows.map(row => [row.original.n, row.other.n, row[""].n, row.duplicate.n]),
      [[1, 1, 2, 2], [1, 2, 1, 1], [1, 1, 2, 2]]);
  }
  await execute<typeof source, void>({
    id: "snapshot.third-child", law, histories: [source],
    driver: verify, model: verify,
    check(rows) { verify(rows); return pass; },
    reached(rows) { verify(rows); return []; },
  });
  assert.equal(shared.n, 1);
});

test("a late index getter runs once per snapshot even when a later row requires cloning", async () => {
  let reads = 0;
  const source = [{ n: 0 }, { n: 1 }, { get n() { return 2; } }];
  Object.defineProperty(source, 1, { enumerable: true, get() { reads++; return { n: 1 }; } });
  Object.defineProperty(source, "__lookupGetter__", { get() { throw new Error("array method read"); } });
  await execute<typeof source, number>({
    id: "snapshot.index-getter", law, histories: [source],
    driver(rows) { rows[1] = { n: -1 }; },
    model: rows => rows[1].n,
    check(rows, _, expected) {
      assert.equal(expected, 1);
      assert.deepEqual(rows, [{ n: 0 }, { n: 1 }, { n: 2 }]);
      return pass;
    },
  });
  assert.equal(reads, 2);
});

test("an extra enumerable key cannot replace a hidden record index", async () => {
  const source = Object.assign([{ n: 0 }, { n: 1 }, { n: 2 }], { note: "kept" });
  Object.defineProperty(source, 1, { enumerable: false });
  const expected = structuredClone(source);
  await execute<typeof source, null>({
    id: "snapshot.hidden-index", law, histories: [source],
    driver(rows) { rows[0].n++; },
    model: () => null,
    check(rows) {
      assert.deepEqual(rows, expected);
      assert.equal(Object.hasOwn(rows, 1), false);
      assert.equal(rows.note, "kept");
      return pass;
    },
  });
});
