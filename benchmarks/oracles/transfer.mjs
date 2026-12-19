import fc from "fast-check";

export const scenarios = {
  months: {
    inputs: fc.array(fc.integer({ min: 0, max: 12 }), { maxLength: 8 }),
    expected: months => months.reduce((sum, m) => sum + m * 365 * 7_200_000, 0),
    observe: ({ date }, months) => months.reduce((sum, m) => sum + date.duration({ months: m }).asMilliseconds(), 0),
    fails: months => months.some(m => m > 0),
  },
  filter: {
    inputs: fc.array(fc.constantFrom("unused", null, true, 0, false), { maxLength: 8 }),
    expected: () => "a=b",
    observe: ({ qs }, keys) => qs.stringify({ a: "b", false: {} }, {
      filter: ["a", ...keys], allowDots: true, encodeDotInKeys: true,
    }),
    fails: keys => keys.includes(false),
  },
};
