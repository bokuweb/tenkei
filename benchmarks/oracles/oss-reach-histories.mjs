const queue = [
  {
    id: "remove-callback",
    run(Queue, effects) {
      const q = new Queue();
      const tasks = ["a", "b", "c"].map(id => () => effects.push(id));
      for (const task of tasks) q.enqueue(task);
      q.dequeue()();
      q.remove(tasks[0]);
      const before = q.size;
      q.remove(tasks[2]);
      const after = q.size;
      q.dequeue()();
      return [before, after, q.size];
    },
    expected: { value: [2, 1, 0], effects: ["a", "b"] },
  },
  {
    id: "drain-prefix",
    run(Queue, effects) {
      const q = new Queue();
      for (let i = 0; i < 103; i++) q.enqueue(() => effects.push(i));
      for (let i = 0; i < 101; i++) q.dequeue()();
      const size = q.size;
      q.dequeue()();
      q.dequeue()();
      return [size, q.size];
    },
    expected: { value: [2, 0], effects: Array.from({ length: 103 }, (_, i) => i) },
  },
];

const payloads = [[], [1, 2], [1, 2, 3], [1, 2, 3, 4], [1, 2, 3, 4, 5], [1, 2, 3, 4, 5, 6]];
const events = [
  {
    id: "once",
    run(Emitter, effects) {
      const emitter = new Emitter();
      emitter.once("tick", x => effects.push(x));
      return [emitter.emit("tick", 1), emitter.emit("tick", 2)];
    },
    expected: { value: [true, false], effects: [1] },
  },
  {
    id: "payloads",
    run(Emitter, effects) {
      const emitter = new Emitter();
      emitter.on("message", (...args) => effects.push(["a", ...args]));
      const before = payloads.map(args => emitter.emit("message", ...args));
      emitter.on("message", (...args) => effects.push(["b", ...args]));
      return before.concat(payloads.map(args => emitter.emit("message", ...args)));
    },
    expected: {
      value: Array(12).fill(true),
      effects: [
        ...payloads.map(args => ["a", ...args]),
        ...payloads.flatMap(args => [["a", ...args], ["b", ...args]]),
      ],
    },
  },
  {
    id: "listeners",
    run(Emitter) {
      const emitter = new Emitter();
      const tag = Symbol("tag");
      const a = () => {}, b = () => {}, c = () => {};
      const listeners = () => emitter.listeners("tick").map(fn => [a, b, c].indexOf(fn));
      const empty = [emitter.listenerCount("tick"), listeners()];
      emitter.on("tick", a);
      const single = listeners();
      emitter.on("tick", b).on("tick", c).on(tag, c);
      const names = emitter.eventNames().map(name => name === tag ? "symbol" : name);
      return [empty, single, names, emitter.listenerCount("tick"), listeners()];
    },
    expected: { value: [[0, []], [0], ["tick", "symbol"], 3, [0, 1, 2]], effects: [] },
  },
  {
    id: "remove-context",
    run(Emitter, effects) {
      const emitter = new Emitter();
      const a = { label: "a" }, b = { label: "b" };
      function record() { effects.push(this.label); }
      emitter.on("tick", record, a).on("tick", record, b);
      emitter.off("tick", record, b);
      const first = emitter.emit("tick");
      emitter.off("tick", record, a);
      const second = emitter.emit("tick");
      emitter.on("tick", record, b).on("tick", record, b);
      emitter.off("tick", record, b);
      return [first, second, emitter.emit("tick")];
    },
    expected: { value: [true, false, false], effects: ["a"] },
  },
  {
    id: "remove-all",
    run(Emitter) {
      const emitter = new Emitter();
      const fn = () => {};
      emitter.on("a", fn).on("b", fn).on("c", fn);
      const absent = emitter.off("absent", fn) === emitter;
      const removed = emitter.off("a") === emitter;
      emitter.removeAllListeners("absent");
      emitter.removeAllListeners("b");
      const names = emitter.eventNames();
      const cleared = emitter.removeAllListeners() === emitter;
      return [absent, removed, names, cleared, emitter.eventNames()];
    },
    expected: { value: [true, true, ["c"], true, []], effects: [] },
  },
];

// Use the VM's Date constructor so instanceof checks see dates from the same realm.
const query = [
  {
    id: "defaults",
    run(stringify, effects, Date) {
      return [stringify(null), stringify({ skip: undefined, time: new Date(0), blank: null })];
    },
    expected: { value: ["", "time=1970-01-01T00%3A00%3A00.000Z&blank="], effects: [] },
  },
  {
    id: "array-keys",
    run(stringify) {
      const obj = { a: ["x y", "z"], b: null };
      return [
        stringify(obj, { arrayFormat: "brackets", encode: false }),
        stringify(obj, { arrayFormat: "repeat", filter: ["a", 0, 1], encodeValuesOnly: true }),
      ];
    },
    expected: { value: ["a[]=x y&a[]=z&b=", "a=x%20y&a=z"], effects: [] },
  },
  {
    id: "comma",
    run(stringify, effects, Date) {
      const obj = { a: [new Date(0), "x y"], b: ["z"], c: [] };
      return stringify(obj, {
        arrayFormat: "comma", commaRoundTrip: true, encodeValuesOnly: true, allowEmptyArrays: true,
      });
    },
    expected: { value: "a=1970-01-01T00%3A00%3A00.000Z,x%20y&b[]=z&c[]", effects: [] },
  },
  {
    id: "dots-sort",
    run(stringify) {
      return stringify({ "b.c": { z: 1, "x.y": 2 }, "a b": null }, {
        encodeDotInKeys: true, strictNullHandling: true, sort: (a, b) => a < b ? -1 : a > b ? 1 : 0,
      });
    },
    expected: { value: "a%20b&b%252Ec.x%252Ey=2&b%252Ec.z=1", effects: [] },
  },
  {
    id: "charset",
    run(stringify) {
      return stringify({ q: "café au lait" }, { format: "RFC1738", charset: "iso-8859-1", charsetSentinel: true });
    },
    expected: { value: "utf8=%26%2310003%3B&q=caf%E9+au+lait", effects: [] },
  },
  {
    id: "utf8-comma",
    run(stringify) {
      return stringify({ q: ["a b", "x&y"], empty: [] }, {
        charset: "utf-8", charsetSentinel: true, arrayFormat: "comma",
      });
    },
    expected: { value: "utf8=%E2%9C%93&q=a%20b%2Cx%26y", effects: [] },
  },
  {
    id: "encoder",
    run(stringify, effects) {
      const encoded = stringify({ "a b": 42 }, {
        encoder(value, encode, charset, kind) {
          effects.push([kind, value]);
          return encode(value);
        },
      });
      return [encoded, stringify({ "a b": null }, { strictNullHandling: true, encode: false })];
    },
    expected: { value: ["a%20b=42", "a b"], effects: [["key", "a b"], ["value", 42]] },
  },
  {
    id: "filtered-dates",
    run(stringify, effects, Date) {
      return stringify({ a: [new Date(0), new Date(1)] }, {
        filter: ["a", 0],
        serializeDate(date) {
          effects.push(date.getTime());
          return date.toISOString();
        },
      });
    },
    expected: { value: "a%5B0%5D=1970-01-01T00%3A00%3A00.000Z", effects: [0] },
  },
  {
    id: "unknown-format",
    run(stringify) {
      return stringify({}, { format: "invalid" });
    },
    expected: { error: "TypeError", effects: [] },
  },
  {
    id: "cycle",
    run(stringify) {
      const item = {};
      item.self = item;
      // Bound recursion even when the cycle guard is disabled.
      return stringify(item, { filter: (prefix, value) => prefix.length < 50 ? value : "" });
    },
    expected: { error: "RangeError", effects: [] },
  },
  {
    id: "shared-object",
    run(stringify) {
      const shared = { key: 42 };
      return stringify({ a: shared, b: { c: shared } }, { allowDots: true });
    },
    expected: { value: "a.key=42&b.c.key=42", effects: [] },
  },
];

export const histories = {
  "yocto-queue": [],
  "p-queue": queue,
  eventemitter3: events,
  qs: query,
};
