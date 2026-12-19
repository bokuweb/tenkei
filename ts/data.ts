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

function fail(path: string, reason: string): never {
  throw new OracleDataError(path + ": " + reason);
}

function propertyValue(property: PropertyDescriptor, path: string, allowHidden = false): unknown {
  if (!("value" in property)) fail(path, "accessor properties are outside the oracle data domain");
  if (!property.enumerable && !allowHidden) fail(path, "hidden properties are outside the oracle data domain");
  return property.value;
}

function inheritedValue(value: object, key: string, path: string): unknown {
  for (let holder: object | null = value; holder !== null; holder = prototypeOf(holder)) {
    const property = descriptor(holder, key);
    if (property !== undefined) return propertyValue(property, path, true);
  }
  return undefined;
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

function snapshot(value: unknown, ordered: boolean): EncodedOracleData {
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
      if (typeof key !== "string") fail(path, "symbol keys are outside the oracle data domain");
      if (errorFields && (key === "stack" || key === "name" || key === "message")) continue;
      const place = keyPath(path, key);
      const property = descriptor(value, key)!;
      const hiddenErrorField = errorFields && (key === "cause" || key === "errors");
      result.push([text(key), encode(propertyValue(property, place, hiddenErrorField), place)]);
    }
    return members(result);
  }

  function container(value: object, path: string): EncodedOracleData {
    if (isProxy(value)) fail(path, "proxies are outside the oracle data domain");
    const prototype = prototypeOf(value);
    for (let holder = prototype; holder !== null; holder = prototypeOf(holder)) {
      if (isProxy(holder)) fail(path, "proxy prototypes are outside the oracle data domain");
      if (holder === domExceptionPrototype) fail(path, "DOMException is outside the oracle data domain");
    }
    if (arrayIsArray(value)) {
      if (!intrinsicPrototype(prototype, "Array")) fail(path, "expected an intrinsic Array");
      const length: number = descriptor(value, "length")!.value;
      const keys = ownKeys(value);
      if (keys.length < length + 1) fail(path, "sparse arrays are outside the oracle data domain");
      if (keys.length > length + 1) fail(path, "extra array properties are outside the oracle data domain");
      const items: EncodedOracleData[] = [];
      for (let index = 0; index < length; index += 1) {
        const place = path + "[" + index + "]";
        const property = descriptor(value, stringify(index));
        if (property === undefined) fail(place, "missing array element");
        items.push(encode(propertyValue(property, place), place));
      }
      return ["array", items];
    }
    if (isMap(value)) {
      if (!intrinsicPrototype(prototype, "Map") || ownKeys(value).length !== 0) {
        fail(path, "expected an intrinsic Map without own properties");
      }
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
      if (!intrinsicPrototype(prototype, "Set") || ownKeys(value).length !== 0) {
        fail(path, "expected an intrinsic Set without own properties");
      }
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
      fail(path, "expected a plain object");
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
        if (active.has(value)) fail(path, "cyclic references are outside the oracle data domain");
        const previous = encoded.get(value);
        if (previous !== undefined) return previous;
        active.add(value);
        const result = container(value, path);
        active.delete(value);
        encoded.set(value, result);
        return result;
      }
      default: return fail(path, typeof value + " values are outside the oracle data domain");
    }
  }

  try {
    return encode(value, "$");
  } catch (cause) {
    if (cause instanceof RangeError) {
      throw new OracleDataError("Observation exceeds the encoding limit", { cause });
    }
    throw cause;
  }
}
