let remaining = 0;

export default function drive(command) {
  if (command === "start") {
    remaining = 1;
    return { remaining, accepted: true };
  }
  if (command !== "reserve") throw new Error("Unknown stock command");
  const accepted = remaining > 0;
  if (accepted) remaining--;
  return { remaining, accepted };
}
