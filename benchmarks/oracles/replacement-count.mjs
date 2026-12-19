export function replacementCount(options) {
  const count = options["replace-count"];
  if (count === undefined) return options.replace ? 1 : 0;
  if (options.replace || !/^[1-9]\d*$/.test(count) || Number(count) > (options.sizes ? 255 : 16383)) {
    throw new Error("Use --replace or a positive --replace-count no larger than the smallest timed input");
  }
  return Number(count);
}
