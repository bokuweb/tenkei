import { types } from "node:util";

type Text = string | ["utf16", number[]];
type Fields = [Text, EncodedOracleData][];

export type EncodedOracleData =
  | ["null" | "undefined"]
  | ["boolean", boolean]
  | ["number" | "bigint", string]
  | ["string", Text]
  | ["array" | "set", EncodedOracleData[]]
  | ["object", Fields]
  | ["map", [EncodedOracleData, EncodedOracleData][]]
  | ["error", EncodedOracleData, EncodedOracleData, Fields];

export class OracleDataError extends TypeError {
  override name = "OracleDataError";
}

class OracleEncodingLimitError extends OracleDataError {
  override name = "OracleEncodingLimitError";
}

const descriptor = Object.getOwnPropertyDescriptor;
const prototypeOf = Object.getPrototypeOf as (value: object) => object | null;
const ownKeys = Reflect.ownKeys;
const apply = Reflect.apply;
const stringify = String;
const domExceptionPrototype = typeof DOMException === "function" ? DOMException.prototype : null;
const arrayIsArray = Array.isArray;
const functionSource = Function.prototype.toString;
const mapForEach = Map.prototype.forEach;
const setForEach = Set.prototype.forEach;
const { isMap, isNativeError, isProxy, isSet } = types;

function text(value: string): Text {
  // JSON parsers can reject isolated UTF-16 surrogates. Preserve them as code units.
  if (/[\uD800-\uDFFF]/u.test(value)) {
    return ["utf16", Array.from({ length: value.length }, (_, index) => value.charCodeAt(index))];
  }
  return value;
}

function intrinsicPrototype(prototype: object | null, kind: string): boolean {
  if (prototype === null) return false;
  const constructor: unknown = descriptor(prototype, "constructor")?.value;
  return typeof constructor === "function" && !isProxy(constructor)
    && descriptor(constructor, "prototype")?.value === prototype
    && apply(functionSource, constructor, []) === "function " + kind + "() { [native code] }";
}

function keyPath(path: string, key: string): string {
  return /^[A-Za-z_$][\w$]*$/.test(key) ? path + "." + key : path + "[" + JSON.stringify(key) + "]";
}

function instanceKind(prototype: object | null): string {
  const ctor: unknown = prototype && descriptor(prototype, "constructor")?.value;
  if (typeof ctor !== "function") return "an object with a custom prototype";
  if (isProxy(ctor)) return "an instance of a proxied class";
  const name: unknown = descriptor(ctor, "name")?.value;
  return typeof name === "string" && name ? name : "an instance of an anonymous class";
}

/**
 * Snapshot a Node.js value as tagged JSON for expected and observed campaign values.
 * Object keys, Map entries, and Set members retain their JavaScript iteration order.
 */
export function encodeOracleData(value: unknown): EncodedOracleData {
  return snapshot(value, true);
}

/** Compare supported data. Arrays remain ordered. */
export function encodeOracleComparison(value: unknown): EncodedOracleData {
  return snapshot(value, false);
}

export function validateObservation(value: unknown, index: number, checkpoint: string): void {
  snapshot(value, true, { index, checkpoint });
}

/** Ordered data for a driver repeat. Intern equal subtrees so sharing neither
 * changes the comparison nor expands a small DAG into an exponential tree. */
export function observationKey(value: unknown, index: number, checkpoint: string): string[] {
  const data = snapshot(value, true, { index, checkpoint });
  const seen = new Map<unknown[], number>();
  const keys = new Map<string, number>();
  const pending: unknown[][] = [data];
  while (pending.length) {
    const node = pending.at(-1)!;
    if (seen.has(node)) {
      pending.pop();
      continue;
    }
    // Visit children before their parent without recursing through the extra
    // arrays that hold tags and fields in the encoded value.
    const depth = pending.length;
    for (const item of node) {
      if (Array.isArray(item) && !seen.has(item)) pending.push(item);
    }
    if (pending.length > depth) continue;
    const key = JSON.stringify(node.map(item => Array.isArray(item) ? { ref: seen.get(item) } : item));
    const id = keys.get(key) ?? keys.size;
    keys.set(key, id);
    seen.set(node, id);
    pending.pop();
  }
  return [...keys.keys()];
}

export function enumeratedHistoryName(value: unknown, index: number, labelled: boolean): string {
  const data = snapshot(value, true, { index });
  if (labelled) return "";
  const quote = (value: Text) => JSON.stringify(typeof value === "string" ? value :
    value[1].map(unit => String.fromCharCode(unit)).join(""));
  const fields = (entries: Fields): string =>
    entries.map(([key, item]) => quote(key) + ":" + render(item)).join(",");
  const memo = new Map<EncodedOracleData, string>();
  function render(item: EncodedOracleData): string {
    const cached = memo.get(item);
    if (cached !== undefined) return cached;
    let result: string;
    switch (item[0]) {
      case "null": case "undefined": return item[0];
      case "boolean": case "number": return String(item[1]);
      case "bigint": return item[1] + "n";
      case "string": return quote(item[1]);
      case "array": result = "[" + item[1].map(render).join(",") + "]"; break;
      case "object": result = "{" + fields(item[1]) + "}"; break;
      case "set": result = "Set{" + item[1].map(render).join(",") + "}"; break;
      case "map": result = "Map{" + item[1].map(([k, v]) => render(k) + "=>" + render(v)).join(",") + "}"; break;
      case "error": result = "Error(" + render(item[1]) + "," + render(item[2]) + "){" + fields(item[3]) + "}"; break;
    }
    memo.set(item, result);
    return result;
  }
  return render(data);
}

function snapshot(value: unknown, ordered: boolean, observation?: { index: number; checkpoint?: string }): EncodedOracleData {
  const where = !observation ? "Observation" : observation.checkpoint === undefined
    ? "history " + observation.index
    : "observation " + observation.index + " (" + JSON.stringify(observation.checkpoint) + ")";

  function fail(path: string, reason: string, kind: string): never {
    if (!observation) throw new OracleDataError(path + ": " + reason);
    const history = observation.checkpoint === undefined;
    throw new OracleDataError(where + (path ? " " + path.trimStart() : "") + ": " + kind + (history ? " is not history data" : " is not observation data"));
  }

  function extraKey(path: string, key: PropertyKey, container: string, reason: string): never {
    if (!observation || typeof key !== "string") fail(path, reason, "a symbol key");
    return fail(keyPath(path, key), reason, "a property on " + container);
  }

  function propertyValue(property: PropertyDescriptor, path: string, allowHidden = false): unknown {
    if (!("value" in property)) fail(path, "accessor properties are outside the oracle data domain", "an accessor");
    if (!property.enumerable && !allowHidden) fail(path, "hidden properties are outside the oracle data domain", "a hidden property");
    return property.value;
  }

  function inheritedValue(value: object, key: string, path: string): unknown {
    for (let holder: object | null = value; holder !== null; holder = prototypeOf(holder)) {
      const property = descriptor(holder, key);
      if (property !== undefined) return propertyValue(property, path, true);
    }
    return undefined;
  }

  function members<T>(items: T[]): T[] {
    if (ordered || items.length < 2) return items;
    return items.map(item => ({ item, key: JSON.stringify(item) }))
      .sort((a, b) => a.key < b.key ? -1 : a.key > b.key ? 1 : 0)
      .map(entry => entry.item);
  }

  const active = new Set<object>();
  const encoded = new WeakMap<object, EncodedOracleData>();

  function fields(value: object, path: string, errorFields = false): Fields {
    const result: Fields = [];
    for (const key of ownKeys(value)) {
      if (typeof key !== "string") fail(path, "symbol keys are outside the oracle data domain", "a symbol key");
      if (errorFields && (key === "stack" || key === "name" || key === "message")) continue;
      const place = keyPath(path, key);
      const property = descriptor(value, key)!;
      const hiddenErrorField = errorFields && (key === "cause" || key === "errors");
      result.push([text(key), encode(propertyValue(property, place, hiddenErrorField), place)]);
    }
    return members(result);
  }

  function container(value: object, path: string): EncodedOracleData {
    if (isProxy(value)) fail(path, "proxies are outside the oracle data domain", "a proxy");
    const prototype = prototypeOf(value);
    for (let holder = prototype; holder !== null; holder = prototypeOf(holder)) {
      if (isProxy(holder)) fail(path, "proxy prototypes are outside the oracle data domain", "an object with a proxy prototype");
      if (holder === domExceptionPrototype) fail(path, "DOMException is outside the oracle data domain", "DOMException");
    }
    if (arrayIsArray(value)) {
      if (!intrinsicPrototype(prototype, "Array")) fail(path, "expected an intrinsic Array", instanceKind(prototype));
      const length: number = descriptor(value, "length")!.value;
      const keys = ownKeys(value);
      if (keys.length < length + 1) fail(path, "sparse arrays are outside the oracle data domain", "a sparse array");
      if (keys.length > length + 1) extraKey(path, keys[length + 1], "an array", "extra array properties are outside the oracle data domain");
      const items: EncodedOracleData[] = [];
      for (let index = 0; index < length; index += 1) {
        const place = path + "[" + index + "]";
        const property = descriptor(value, stringify(index));
        if (property === undefined) fail(observation ? path : place, "missing array element", "a sparse array");
        items.push(encode(propertyValue(property, place), place));
      }
      return ["array", items];
    }
    if (isMap(value)) {
      const reason = "expected an intrinsic Map without own properties";
      if (!intrinsicPrototype(prototype, "Map")) fail(path, reason, instanceKind(prototype));
      const key = ownKeys(value)[0];
      if (key !== undefined) extraKey(path, key, "a Map", reason);
      const entries: [EncodedOracleData, EncodedOracleData][] = [];
      apply(mapForEach, value, [(item: unknown, key: unknown) => {
        const index = entries.length;
        entries.push([
          encode(key, path + " map key " + index),
          encode(item, path + " map value " + index),
        ]);
      }]);
      return ["map", members(entries)];
    }
    if (isSet(value)) {
      const reason = "expected an intrinsic Set without own properties";
      if (!intrinsicPrototype(prototype, "Set")) fail(path, reason, instanceKind(prototype));
      const key = ownKeys(value)[0];
      if (key !== undefined) extraKey(path, key, "a Set", reason);
      const items: EncodedOracleData[] = [];
      apply(setForEach, value, [(item: unknown) => {
        items.push(encode(item, path + " set item " + items.length));
      }]);
      return ["set", members(items)];
    }
    if (isNativeError(value)) {
      const namePath = path + ".name";
      const messagePath = path + ".message";
      return [
        "error",
        encode(inheritedValue(value, "name", namePath), namePath),
        encode(inheritedValue(value, "message", messagePath), messagePath),
        fields(value, path, true),
      ];
    }
    if (prototype !== null && !intrinsicPrototype(prototype, "Object")) {
      fail(path, "expected a plain object", observation && value instanceof Error
        ? "an old-style Error without the native brand" : instanceKind(prototype));
    }
    return ["object", fields(value, path)];
  }

  function encode(value: unknown, path: string): EncodedOracleData {
    if (value === null) return ["null"];
    switch (typeof value) {
      case "undefined": return ["undefined"];
      case "boolean": return ["boolean", value];
      case "number": return ["number", Object.is(value, -0) ? "-0" : stringify(value)];
      case "bigint": return ["bigint", stringify(value)];
      case "string": return ["string", text(value)];
      case "object": {
        if (active.has(value)) fail(path, "cyclic references are outside the oracle data domain", "a cycle");
        const previous = encoded.get(value);
        if (previous !== undefined) return previous;
        active.add(value);
        const result = container(value, path);
        active.delete(value);
        encoded.set(value, result);
        return result;
      }
      default: return fail(path, typeof value + " values are outside the oracle data domain", "a " + typeof value);
    }
  }

  try {
    return encode(value, observation ? "" : "$");
  } catch (cause) {
    if (cause instanceof RangeError) {
      throw new OracleEncodingLimitError(where + ": the value is deeper or larger than the framework's encoding limit", { cause });
    }
    throw cause;
  }
}
