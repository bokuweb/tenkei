import { replayIO, type IOTape } from "../ts/io.ts";
import { replayNodeIO, type NodeIOTape } from "../ts/node-io.ts";

export type Recording = { law: string; trace: string } & (
  | { version: 1; tape: IOTape }
  | { version: 2; tape: NodeIOTape }
);

export function recordingReplay(recording: Recording) {
  if ((recording?.version !== 1 && recording?.version !== 2) ||
      recording.tape?.version !== recording.version ||
      typeof recording.law !== "string" || !recording.law.trim() || typeof recording.trace !== "string") {
    throw new Error("Invalid Tenkei recording");
  }
  return recording.version === 2 ? replayNodeIO : replayIO;
}
