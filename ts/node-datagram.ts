import type { RemoteInfo, Socket } from "node:dgram";
import { EventEmitter } from "node:events";
import type { Session } from "./io-session.ts";
import { Channel, type Channels } from "./node-channel.ts";

type DatagramEvent = ["listening"] | ["connect"] | ["close"] | ["error", Error]
  | ["message", Buffer, RemoteInfo] | ["sent", number, Error | null, number];

type Sent = (error: Error | null, bytes: number) => void;

export function createDatagram(io: Session, channels: Channels, args: unknown[], create: (options: unknown) => Socket) {
  const events = new Channel<DatagramEvent>(io, channels, "dgram");
  const callbacks = new Map<number, Sent>();
  let next = 0;
  let live: Socket | undefined;
  const socket = new EventEmitter();
  if (typeof args[1] === "function") socket.on("message", args[1] as (data: Buffer, info: RemoteInfo) => void);
  events.sync("create", args.slice(0, 1), () => {
    const peer = live = create(args[0]);
    peer.on("listening", () => events.send(["listening"]));
    peer.on("connect", () => events.send(["connect"]));
    peer.on("error", error => events.send(["error", error]));
    peer.on("message", (data, info) => events.send(["message", data, { ...info }]));
    peer.on("close", () => events.send(["close"]));
  });

  for (const method of ["bind", "connect", "disconnect", "close", "send", "address", "remoteAddress",
    "setBroadcast", "setTTL", "getRecvBufferSize", "getSendBufferSize", "setRecvBufferSize", "setSendBufferSize",
    "getSendQueueSize", "getSendQueueCount", "ref", "unref"] as const) {
    Object.assign(socket, { [method]: (...params: unknown[]) => {
      const callback = typeof params.at(-1) === "function" ? params.pop() as Sent : undefined;
      const id = next++;
      if (callback && method === "send") callbacks.set(id, callback);
      if (callback && method !== "send") socket.once(method === "bind" ? "listening" : method, callback);
      const chain = ["bind", "close", "ref", "unref", "setBroadcast"].includes(method);
      const result = events.sync(method, [params, !!callback], () => {
        if (callback && method === "send") {
          params.push((error: Error | null, bytes: number) => events.send(["sent", id, error, bytes]));
        }
        const value = Reflect.apply(live![method], live, params);
        return chain ? undefined : value;
      });
      return chain ? socket : result;
    } });
  }

  events.listen(frame => {
    switch (frame[0]) {
      case "message": events.emit(socket, "message", frame[1], frame[2]); break;
      case "error": events.emit(socket, "error", frame[1]); break;
      case "connect": case "listening": events.emit(socket, frame[0]); break;
      case "sent": {
        const callback = callbacks.get(frame[1]);
        if (!callback) return io.unsupported("unexpected datagram acknowledgement");
        callbacks.delete(frame[1]);
        io.callback(() => callback(frame[2], frame[3]));
        break;
      }
      case "close": events.emit(socket, "close"); return false;
      default: return io.unsupported("invalid datagram event");
    }
    return true;
  }, () => {
    try { live?.close(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ERR_SOCKET_DGRAM_NOT_RUNNING") throw error;
    }
  });
  return socket;
}
