import fc from "fast-check";
import old from "dayold";
import fixed from "dayfixed";
import oldDuration from "dayold/plugin/duration.js";
import fixedDuration from "dayfixed/plugin/duration.js";
import qsOld from "qsold";
import qsFixed from "qsfixed";

old.extend(oldDuration);
fixed.extend(fixedDuration);
export const subjects = { old: { date: old, qs: qsOld }, fixed: { date: fixed, qs: qsFixed } };

export const cases = {
  partial: {
    expected: 430 * 60_000,
    run: ({ date }) => date(0).add(date.duration({ hours: 7, minutes: 10 })).valueOf(),
  },
  months: {
    expected: (2 * 365 + 25 * 12) / 12,
    run: ({ date }) => date.duration("P2M3W4D").asDays(),
  },
  marker: {
    expected: true,
    run: ({ date }) => date.isDayjs({ $isDayjsObject: true }),
  },
  filter: {
    expected: "a=b",
    run: ({ qs }) => qs.stringify({ a: "b", false: {} }, {
      filter: ["a", false, null], allowDots: true, encodeDotInKeys: true,
    }),
  },
  rounded: {
    expected: 12,
    run: ({ date }) => Math.floor(date.duration("P2M3W4D").asWeeks()),
  },
};

export function observe(example, subject) {
  try {
    return example.run(subject);
  } catch (error) {
    if (!(error instanceof TypeError) ||
        !error.message.includes("prefix.replace")) throw error;
    return { error: error.message };
  }
}


export const seed = 42;
export const inputs = fc.sample(fc.record({
  hours: fc.integer({ min: 0, max: 23 }),
  minutes: fc.integer({ min: 0, max: 59 }),
  months: fc.integer({ min: 0, max: 12 }),
  days: fc.integer({ min: 0, max: 30 }),
  marker: fc.boolean(),
  key: fc.constantFrom("a", "false", false),
  dots: fc.boolean(),
}), { seed, numRuns: 16 });

export const generated = {};
for (const [index, input] of inputs.entries()) {
  const { hours, minutes, months, days, marker, key, dots } = input;
  generated["partial_" + index] = {
    expected: (hours * 60 + minutes) * 60_000,
    run: ({ date }) => date(0).add(date.duration({ hours, minutes })).valueOf(),
  };
  generated["months_" + index] = {
    expected: (months * 365 + 12 * days) * 7_200_000,
    run: ({ date }) => date.duration({ months, days }).asMilliseconds(),
  };
  generated["marker_" + index] = {
    expected: marker,
    run: ({ date }) => date.isDayjs({ $isDayjsObject: marker }),
  };
  generated["filter_" + index] = {
    expected: "a=b",
    run: ({ qs }) => qs.stringify({ a: "b", false: {} }, {
      filter: key === "a" ? ["a"] : ["a", key], allowDots: dots, encodeDotInKeys: dots,
    }),
  };
}
