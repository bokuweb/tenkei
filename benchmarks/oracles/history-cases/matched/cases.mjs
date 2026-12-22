import fc from "fast-check";

export const rules = {
  tilde: {
    pr: 878,
    statement: "With includePrerelease, ~1.2 includes prereleases of 1.2.0",
    evaluate: (semver, v) => semver.satisfies(v, "~1.2", { includePrerelease: true }),
    expected: {
      "1.1.9": false, "1.2.0-alpha": true, "1.2.0": true, "1.2.1-alpha": true,
      "1.2.1": true, "1.2.9": true, "1.3.0-alpha": false, "1.3.0": false,
    },
  },
  caret: {
    pr: 872,
    statement: "Even with includePrerelease, ^0.2.0 starts at the explicit stable release",
    evaluate: (semver, v) => semver.satisfies(v, "^0.2.0", { includePrerelease: true }),
    expected: {
      "0.1.9": false, "0.2.0-alpha": false, "0.2.0": true, "0.2.1-alpha": true,
      "0.2.1": true, "0.2.9": true, "0.3.0-alpha": false, "0.3.0": false,
    },
  },
  xrange: {
    pr: 874,
    statement: "Reject numeric components after an x-range wildcard",
    evaluate: (semver, range) => semver.validRange(range) !== null,
    expected: {
      "1.2.3": true, "1.2.x": true, "1.x.3": false, "1.x.x": true,
      "*.2.3": false, "x.x.2": false, "1.x": true, "x": true,
    },
  },
  subset: {
    pr: 867,
    statement: "A prerelease lower bound can narrow a range that allows prereleases of the same version",
    evaluate: (semver, v) => semver.subset(">=" + v + " <1.9.0", ">=1.2.3-0 <2.0.0"),
    expected: {
      "1.2.2": false, "1.2.3-alpha": true, "1.2.3": true, "1.2.4-alpha": false,
      "1.2.4": true, "1.3.0-alpha": false, "1.3.0": true, "1.4.0": true,
    },
  },
};

export const operations = 8;
export function histories(rule) {
  const choice = fc.constantFrom(...Object.keys(rule.expected));
  return fc.noShrink(fc.array(choice, { minLength: operations, maxLength: operations })).map(Object.freeze);
}
