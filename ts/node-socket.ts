import net from "node:net";
import { Channel, type Channels } from "./node-channel.ts";
import type { Session } from "./io-session.ts";

type Address = { address: string; port: number; family: string };
type Endpoints = [Address, Address];
type SocketEvent =
  | ["connect", Address, Address]
  | ["data", Buffer] | ["end"] | ["timeout"]
  | ["error", Error] | ["close", boolean];
type Done = (error?: Error | null) => void;

export function connectSocket(io: Session, channels: Channels, socket: net.Socket, raw: unknown[],
  connect: (target: net.Socket, params: unknown[]) => void) {
  const args = Array.isArray(raw[0]) ? [...raw[0]] : [...raw];
  const ready = typeof args.at(-1) === "function" ? args.pop() as () => void : undefined;
  const input = args[0];
  if (socket.constructor !== net.Socket || socket.connecting || socket.destroyed || socket.remoteAddress) {
    return io.unsupported("socket type or reconnect");
  }
  const events = new Channel<SocketEvent>(io, channels, "net");
  let live: net.Socket | undefined;
  const settings = input && typeof input === "object" ? input : {};
  const key = typeof input === "object" ? Object.fromEntries(
    ["host", "port", "path", "family", "localAddress", "localPort", "timeout", "noDelay", "keepAlive",
      "keepAliveInitialDelay", "autoSelectFamily", "autoSelectFamilyAttemptTimeout", "lookup", "signal"]
      .filter(name => Object.hasOwn(settings, name)).map(name => [name, Reflect.get(settings, name)]),
  ) : args;
  events.sync("connect", [key, socket.allowHalfOpen], () => {
    const peer = live = new net.Socket({ allowHalfOpen: true });
    peer.on("connect", () => events.send(["connect", ...endpoints(peer)]));
    if ("timeout" in settings && typeof settings.timeout === "number") peer.setTimeout(settings.timeout);
    connect(peer, args);
  });
  socket.setTimeout(0);
  if (ready) socket.once("connect", ready);
  return bridge(io, channels, events, socket, live);
}

function endpoints(peer: net.Socket): Endpoints {
  const local = peer.address() as Address;
  return [{ address: local.address, family: local.family, port: local.port },
    { address: peer.remoteAddress!, family: peer.remoteFamily!, port: peer.remotePort! }];
}

function bridge(io: Session, channels: Channels, events: Channel<SocketEvent>, socket: net.Socket,
  live?: net.Socket, accepted?: Endpoints) {
  let bytesRead = 0;
  let bytesWritten = 0;
  let connected = false;
  let ended = false;
  live?.on("data", chunk => events.send(["data", chunk]));
  live?.on("timeout", () => events.send(["timeout"]));
  live?.on("end", () => events.send(["end"]));
  live?.on("error", error => events.send(["error", error]));
  live?.on("close", hadError => events.send(["close", hadError]));
  socket.on("error", error => {
    if (socket.listenerCount("error") === 1) channels.reject(error);
  });
  Object.assign(socket, {
    connecting: true,
    _read() {},
    _writev: null,
    _write(bytes: Buffer, _encoding: string, done: Done) {
      bytesWritten += bytes.length;
      events.call<void>("write", bytes, () => new Promise((resolve, reject) => {
        live!.write(bytes, error => error ? reject(error) : resolve());
      })).then(() => done(), done);
    },
    _final(done: Done) {
      events.call<void>("end", null, () => new Promise(resolve => live!.end(resolve))).then(() => done(), done);
    },
    _destroy(error: Error | null, done: Done) {
      if (!ended) live?.destroy();
      done(error);
    },
    setTimeout(ms: number, callback?: () => void) {
      if (callback) socket.once("timeout", callback);
      events.sync("timeout", ms, () => { live!.setTimeout(ms); });
      return socket;
    },
    setNoDelay(enabled?: boolean) { live?.setNoDelay(enabled); return socket; },
    setKeepAlive(enabled?: boolean, delay?: number) { live?.setKeepAlive(enabled, delay); return socket; },
  });
  Object.defineProperties(socket, {
    bytesRead: { get: () => bytesRead }, bytesWritten: { get: () => bytesWritten },
    pending: { get: () => !connected },
  });
  function setEndpoints(local: Address, remote: Address) {
    connected = true;
    Object.assign(socket, { connecting: false, address: () => ({ ...local }) });
    Object.defineProperties(socket, {
      localAddress: { value: local.address }, localPort: { value: local.port }, localFamily: { value: local.family },
      remoteAddress: { value: remote.address }, remotePort: { value: remote.port }, remoteFamily: { value: remote.family },
    });
  }
  if (accepted) setEndpoints(...accepted);
  events.listen(frame => {
    switch (frame[0]) {
      case "connect": {
        setEndpoints(frame[1], frame[2]);
        socket.emit("connect");
        socket.emit("ready");
        break;
      }
      case "data":
        bytesRead += frame[1].length;
        socket.push(frame[1]);
        break;
      case "timeout": socket.emit("timeout"); break;
      case "end": socket.push(null); break;
      case "error": socket.destroy(frame[1]); break;
      case "close":
        ended = true;
        Object.assign(socket, { connecting: false });
        socket.destroy();
        socket.emit("close", frame[1]);
        return false;
      default: return io.unsupported("invalid socket event");
    }
    return true;
  }, () => { live?.destroy(); });
  return socket;
}

type ServerEvent = ["listening", ReturnType<net.Server["address"]>] | ["connection", Endpoints]
  | ["error", Error] | ["close"];

export function listenServer(io: Session, channels: Channels, server: net.Server, args: unknown[],
  listen: (target: net.Server, params: unknown[]) => void) {
  if (server.constructor !== net.Server || server.listening) return io.unsupported("server type or relisten");
  const ready = typeof args.at(-1) === "function" ? args.pop() as () => void : undefined;
  const events = new Channel<ServerEvent>(io, channels, "net.server");
  const clients: net.Socket[] = [];
  const allowHalfOpen = Boolean(Reflect.get(server, "allowHalfOpen"));
  let live: net.Server | undefined;
  let address: ReturnType<net.Server["address"]> = null;
  events.sync("listen", [args, allowHalfOpen], () => {
    const listener = live = new net.Server({ allowHalfOpen: true, pauseOnConnect: true });
    listener.on("listening", () => events.send(["listening", listener.address()]));
    listener.on("connection", socket => {
      clients.push(socket);
      events.send(["connection", endpoints(socket)]);
    });
    listener.on("close", () => events.send(["close"]));
    listener.on("error", error => events.send(["error", error]));
    listen(listener, args);
  });
  if (ready) server.once("listening", ready);
  Object.defineProperty(server, "listening", { configurable: true, get: () => address !== null });
  Object.assign(server, {
    address: () => address,
    close(callback?: () => void) {
      if (callback) server.once("close", callback);
      events.sync("close", null, () => { live!.close(); });
      address = null;
      return server;
    },
    getConnections(callback: (error: Error | null, count: number) => void) {
      events.call<number>("count", null, () => new Promise((resolve, reject) =>
        live!.getConnections((error, count) => error ? reject(error) : resolve(count))))
        .then(count => callback(null, count), error => callback(error, 0));
    },
  });
  events.listen(frame => {
    switch (frame[0]) {
      case "listening":
        address = frame[1];
        server.emit("listening");
        break;
      case "connection": {
        const peer = clients.shift();
        const socket = bridge(io, channels, new Channel<SocketEvent>(io, channels, "net.inbound"),
          new net.Socket({ allowHalfOpen }), peer, frame[1]);
        server.emit("connection", socket);
        peer?.resume();
        break;
      }
      case "error":
        server.emit("error", frame[1]);
        if (!address) return false;
        break;
      case "close":
        address = null;
        server.emit("close");
        return false;
      default: return io.unsupported("invalid server event");
    }
    return true;
  }, () => {
    for (const client of clients) client.destroy();
    live?.close();
  });
  return server;
}
