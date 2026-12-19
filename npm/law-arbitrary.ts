import { loadTenkei } from "./node-loader.ts";

const wasm = await loadTenkei();
type Word = () => number;
type Shrink<T> = (value: T) => Iterable<T>;

export type FastCheckReplay<T> = {
  replay: (params: { seed: number; path: string; numRuns: 1 }) => readonly T[];
};

export function fastCheckReplay<T>(replay: FastCheckReplay<T>["replay"]): FastCheckReplay<T> {
  return { replay };
}

export type FastCheckCampaign<T> = {
  constructed?: {
    canShrinkWithoutContext(value: unknown): boolean;
    shrink(value: T, context: unknown): Iterable<{ value: T; context: unknown }>;
  };
  samples: (params: { seed: number; path?: string; numRuns: number }) => readonly T[];
};

export function fastCheckCampaign<T>(
  samples: FastCheckCampaign<T>["samples"],
  constructed?: FastCheckCampaign<T>["constructed"],
): FastCheckCampaign<T> {
  return { samples, constructed };
}

export class Arbitrary<T> {
  readonly draw: (next: Word) => T;
  readonly shrink: Shrink<T>;

  constructor(draw: (next: Word) => T, shrink: Shrink<T> = () => []) {
    this.draw = draw;
    this.shrink = shrink;
  }

  sample(seed: number, index = 0): T {
    const stream = wasm.oracleRandomWord(seed, index);
    let cursor = 0;
    return this.draw(() => wasm.oracleRandomWord(stream, cursor++));
  }

  filter(accept: (value: T) => boolean): Arbitrary<T> {
    const base = this;
    return new Arbitrary(next => {
      for (let i = 0; i < 1000; i++) {
        const value = base.draw(next);
        if (accept(value)) return value;
      }
      throw new RangeError("No generated value satisfied the filter after 1000 attempts");
    }, function* (value) {
      for (const candidate of base.shrink(value)) if (accept(candidate)) yield candidate;
    });
  }

  map<U>(apply: (value: T) => U, unmap?: (value: U) => T): Arbitrary<U> {
    const base = this;
    return new Arbitrary(next => apply(base.draw(next)), function* (value) {
      if (unmap) for (const candidate of base.shrink(unmap(value))) yield apply(candidate);
    });
  }
}

function integer({ min = -2147483648, max = 2147483647 } = {}) {
  const size = max - min + 1;
  if (!Number.isSafeInteger(min) || !Number.isSafeInteger(max) || size < 1 || size > 2 ** 32) {
    throw new RangeError("Expected a nonempty integer range with at most 2^32 values");
  }
  const target = Math.max(min, Math.min(0, max));
  return new Arbitrary<number>(next => {
    let offset;
    do offset = wasm.oracleBoundedWord(next(), size); while (offset === undefined);
    return min + offset;
  }, value => wasm.oracleShrinkInteger(value, target));
}

function boolean() {
  return new Arbitrary(next => (next() & 1) === 1, value => value ? [false] : []);
}

function constant<T>(value: T) {
  return new Arbitrary(() => structuredClone(value));
}

function constantFrom<T>(first: T, ...rest: T[]) {
  const values = [first, ...rest];
  const index = integer({ min: 0, max: values.length - 1 });
  return new Arbitrary(next => structuredClone(values[index.draw(next)]),
    value => Object.is(value, first) ? [] : [first]);
}

type Length = { minLength?: number; maxLength?: number };

function array<T>(element: Arbitrary<T>, { minLength = 0, maxLength = Math.max(16, minLength) }: Length = {}) {
  if (minLength < 0) throw new RangeError("Negative array length");
  const length = integer({ min: minLength, max: maxLength });
  return new Arbitrary<T[]>(next => Array.from({ length: length.draw(next) }, () => element.draw(next)),
    function* (value) {
      for (let size = value.length - minLength; size; size = Math.floor(size / 2)) {
        for (let start = 0; start + size <= value.length; start++) {
          yield [...value.slice(0, start), ...value.slice(start + size)];
        }
      }
      for (const [i, item] of value.entries()) {
        for (const candidate of element.shrink(item)) yield [...value.slice(0, i), candidate, ...value.slice(i + 1)];
      }
    });
}

function string(length?: Length) {
  return array(integer({ min: 32, max: 126 }), length)
    .map(codes => codes.map(code => String.fromCharCode(code)).join(""), text => Array.from(text, c => c.charCodeAt(0)));
}

function record<T extends Record<string, unknown>>(fields: { [K in keyof T]: Arbitrary<T[K]> }) {
  const keys = Object.keys(fields) as (keyof T)[];
  return new Arbitrary<T>(next => Object.fromEntries(keys.map(key => [key, fields[key].draw(next)])) as T,
    function* (value) {
      for (const key of keys) {
        for (const candidate of fields[key].shrink(value[key])) yield { ...value, [key]: candidate };
      }
    });
}

export const arbitrary = { integer, boolean, string, array, record, constant, constantFrom };
