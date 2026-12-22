import { createRequire } from "node:module";
import fc from "fast-check";

const require = createRequire(import.meta.url);
export const bounds = {
  iso: [1, 59999],
  week: [1, 7],
  entity: [0x2600, 0x26ff],
};

export function draws(id) {
  const [min, max] = bounds[id];
  return fc.array(fc.integer({ min, max }), { minLength: 32, maxLength: 32 });
}

export function rules(version) {
  const name = version === "before" ? "dayold" : "dayfixed";
  const day = require(name);
  for (const plugin of ["duration", "utc", "timezone"]) day.extend(require(name + "/plugin/" + plugin));
  day.locale({ name: "monday", weekStart: 1 }, null, true);
  const qs = require(version === "before" ? "qsold" : "qsfixed");
  function parse(n, comma) {
    try {
      return qs.parse("a[]=1" + comma + "%26%23" + n + "%3B", {
        comma: true, charset: "iso-8859-1", interpretNumericEntities: true,
      });
    } catch (error) {
      if (!(error instanceof TypeError)) throw error;
      return { error: error.name, message: error.message };
    }
  }
  return {
    iso: {
      statement: "Represent a positive duration under one minute with millisecond precision",
      actual: ms => day.duration(ms).toISOString(),
      expected: ms => "PT" + ms / 1000 + "S",
    },
    week: {
      statement: "Keep Monday as the week start after converting a January 1 to 7 noon UTC to Paris",
      actual(d) {
        const date = day.utc(Date.UTC(2024, 0, d, 12)).locale("monday");
        return [date, date.tz("Europe/Paris")].map(x => x.startOf("week").format("YYYY-MM-DD"));
      },
      expected: () => ["2024-01-01", "2024-01-01"],
    },
    entity: {
      statement: "Decode a numeric entity after an encoded or literal comma in an ISO-8859-1 array field",
      actual: n => [parse(n, "%2C"), parse(n, ",")],
      expected: n => [0, 1].map(() => ({ a: ["1," + String.fromCharCode(n)] })),
    },
  };
}
