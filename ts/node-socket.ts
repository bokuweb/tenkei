import { X509Certificate } from "node:crypto";
import http from "node:http";
import net from "node:net";
import tls, { type TLSSocket } from "node:tls";
import { Channel, type Channels } from "./node-channel.ts";
import type { Session } from "./io-session.ts";

type Address = { address: string; port: number; family: string };
type Endpoints = [Address, Address];
type SocketEvent =
  | ["connect", Address, Address]
  | ["secureConnect", ReturnType<typeof handshake>]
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

function handshake(peer: TLSSocket) {
  return {
    servername: Reflect.get(peer, "servername"), authorized: peer.authorized, authorizationError: peer.authorizationError,
    alpnProtocol: peer.alpnProtocol, protocol: peer.getProtocol(), cipher: { ...peer.getCipher() },
    certificate: peer.getPeerX509Certificate()?.raw,
  };
}

function applyHandshake(io: Session, socket: net.Socket, info: ReturnType<typeof handshake>) {
  const { protocol, cipher, certificate, ...state } = info;
  const peer = certificate && new X509Certificate(certificate);
  Object.assign(socket, state, {
    encrypted: true, secureConnecting: false, getProtocol: () => protocol, getCipher: () => ({ ...cipher }),
    getPeerX509Certificate: () => peer,
    getPeerCertificate: (detailed?: boolean) => {
      if (detailed) return io.unsupported("detailed TLS certificate chain");
      return peer?.toLegacyObject() ?? {};
    },
  });
}

export function connectTLS(io: Session, channels: Channels, args: unknown[], connect: (args: unknown[]) => TLSSocket) {
  const ready = typeof args.at(-1) === "function" ? args.pop() as () => void : undefined;
  const options = args.find((value): value is Record<string, unknown> => !!value && typeof value === "object");
  if (options?.socket || options?.secureContext || options?.session) return io.unsupported("custom TLS transport or session");
  const key = args.map(value => options && value === options
    ? Object.fromEntries(Object.entries(options).filter(([name]) => name !== "_defaultAgent" && name !== "agent"))
    : value);
  const events = new Channel<SocketEvent>(io, channels, "tls");
  let live: TLSSocket | undefined;
  events.sync("connect", key, () => {
    const peer = live = connect(args);
    peer.once("connect", () => events.send(["connect", ...endpoints(peer)]));
    peer.once("secureConnect", () => events.send(["secureConnect", handshake(peer)]));
  });
  const socket = new net.Socket({ allowHalfOpen: options?.allowHalfOpen === true });
  Object.assign(socket, { encrypted: true, authorized: false, secureConnecting: true, alpnProtocol: null,
    getProtocol: () => null, getCipher: () => undefined, getPeerCertificate: () => ({}),
    getPeerX509Certificate: () => undefined });
  if (ready) socket.once("secureConnect", ready);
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
        events.emit(socket, "connect");
        events.emit(socket, "ready");
        break;
      }
      case "secureConnect": {
        applyHandshake(io, socket, frame[1]);
        events.emit(socket, "secureConnect");
        break;
      }
      case "data":
        bytesRead += frame[1].length;
        socket.push(frame[1]);
        break;
      case "timeout": events.emit(socket, "timeout"); break;
      case "end": socket.push(null); break;
      case "error": socket.destroy(frame[1]); break;
      case "close":
        ended = true;
        Object.assign(socket, { connecting: false });
        socket.destroy();
        events.emit(socket, "close", frame[1]);
        return false;
      default: return io.unsupported("invalid socket event");
    }
    return true;
  }, () => { live?.destroy(); });
  return socket;
}

type ServerEvent = ["listening", ReturnType<net.Server["address"]>] | ["connection", Endpoints]
  | ["secureConnection", Endpoints, ReturnType<typeof handshake>]
  | ["error", Error] | ["close"];

export function listenServer(io: Session, channels: Channels, server: net.Server, args: unknown[],
  listen: (target: net.Server, params: unknown[]) => void, options?: tls.TlsOptions) {
  const plain = server.constructor === net.Server || server.constructor === http.Server;
  if ((!options && !plain) || server.listening) return io.unsupported("server type or relisten");
  const ready = typeof args.at(-1) === "function" ? args.pop() as () => void : undefined;
  const events = new Channel<ServerEvent>(io, channels, options ? "tls.server" : "net.server");
  const clients: net.Socket[] = [];
  const allowHalfOpen = Boolean(Reflect.get(server, "allowHalfOpen"));
  let live: net.Server | undefined;
  let address: ReturnType<net.Server["address"]> = null;
  events.sync("listen", options ? [args, options] : [args, allowHalfOpen], () => {
    const listener = live = options ? new tls.Server(options) : new net.Server({ allowHalfOpen: true, pauseOnConnect: true });
    listener.on("listening", () => events.send(["listening", listener.address()]));
    if (listener instanceof tls.Server) {
      listener.on("secureConnection", peer => {
        clients.push(peer.pause());
        events.send(["secureConnection", endpoints(peer), handshake(peer)]);
      });
      listener.on("tlsClientError", error => channels.reject(error));
    } else {
      listener.on("connection", socket => {
        clients.push(socket);
        events.send(["connection", endpoints(socket)]);
      });
    }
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
      const count = events.call<number>("count", null, () => new Promise((resolve, reject) =>
        live!.getConnections((error, count) => error ? reject(error) : resolve(count))));
      io.callback(() => count.then(value => callback(null, value), error => callback(error, 0)));
    },
  });
  events.listen(frame => {
    switch (frame[0]) {
      case "listening":
        address = frame[1];
        events.emit(server, "listening");
        break;
      case "connection": case "secureConnection": {
        const peer = clients.shift();
        const socket = bridge(io, channels, new Channel<SocketEvent>(io, channels, "net.inbound"),
          new net.Socket({ allowHalfOpen }), peer, frame[1]);
        if (frame[0] === "secureConnection") applyHandshake(io, socket, frame[2]);
        Object.assign(socket, { server });
        events.emit(server, frame[0], socket);
        peer?.resume();
        break;
      }
      case "error":
        events.emit(server, "error", frame[1]);
        if (!address) return false;
        break;
      case "close":
        address = null;
        events.emit(server, "close");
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
