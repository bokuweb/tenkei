export function createDriver() {
  let remaining;
  return command => {
    switch (command) {
      case "start":
      case "release":
        remaining = 1;
        break;
      case "reserve":
        if (remaining > 0) remaining--;
        break;
      default:
        throw Error("Unknown command");
    }
    return remaining;
  };
}
