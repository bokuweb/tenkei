export class IOReplayError extends Error {
  override name = "IOReplayError";
  readonly kind: "invalid" | "drift" | "exhausted" | "unused" | "pending" | "closed" | "busy";

  constructor(kind: IOReplayError["kind"], message: string) {
    super(message);
    this.kind = kind;
  }
}
