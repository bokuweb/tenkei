import { hash } from "node:crypto";
import fs from "node:fs";
import type { IOCodec, Session } from "./io-session.ts";

export const descriptorOps = new Set([
  "open", "close", "read", "write", "readv", "writev", "fstat", "fchmod", "fchown", "futimes", "ftruncate", "fsync", "fdatasync",
]);

export function digest(text: string) {
  return hash("sha256", text, "base64");
}

export function byteView(view: ArrayBufferView) {
  return view instanceof Uint8Array ? view : new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
}

type Transfer = { input: unknown[]; buffer: unknown; read?: Uint8Array[] };

function transfer(io: Session, op: string, args: unknown[]): Transfer {
  const [fd, data, ...params] = args;
  if (op === "readv" || op === "writev") {
    if (!Array.isArray(data) || !data.every(ArrayBuffer.isView)) return io.unsupported(op);
    const views = data.map(byteView);
    if (op === "writev") return { input: [fd, views, ...params], buffer: data };
    return { input: [fd, views.map(b => b.byteLength), ...params], buffer: data, read: views };
  }
  if (op === "write" && typeof data === "string") return { input: args, buffer: data };
  if (!ArrayBuffer.isView(data) || params.length > 3) return io.unsupported(op);
  const { offset, length } = byteRange(io, data, params);
  const input = [fd, data.byteLength, ...params];
  const range = byteView(data).subarray(offset, offset + length);
  if (op === "write") return { input: [...input, range], buffer: data };
  return { input, buffer: data, read: [range] };
}

function byteRange(io: Session, data: ArrayBufferView, params: unknown[]) {
  const [first, size, start] = params;
  const options = params.length === 1 && typeof first === "object" && first !== null ? first as fs.ReadOptions : undefined;
  const offset = (options ? options.offset : first) ?? 0;
  if (typeof offset !== "number") return io.unsupported("buffer offset");
  const length = (options ? options.length : size) ?? data.byteLength - offset;
  const position = (options ? options.position : start) ?? null;
  if (typeof length !== "number" || (position !== null && typeof position !== "number" && typeof position !== "bigint")) {
    return io.unsupported("buffer range");
  }
  return { offset, length, position };
}

function restore(io: Session, buffers: Uint8Array[], bytes: unknown) {
  if (!(bytes instanceof Uint8Array)) return io.unsupported("invalid descriptor read");
  let cursor = 0;
  for (const buffer of buffers) {
    const part = bytes.subarray(cursor, cursor + buffer.byteLength);
    buffer.set(part);
    cursor += part.byteLength;
    if (cursor === bytes.byteLength) break;
  }
  if (cursor !== bytes.byteLength) return io.unsupported("oversized descriptor read");
  return cursor;
}

function readArgs(io: Session, args: unknown[]) {
  if (ArrayBuffer.isView(args[0])) return args;
  const options = args[0] ?? {};
  if (typeof options !== "object" || args.length > 1) return io.unsupported("read options");
  const { buffer = Buffer.alloc(16384), ...range } = options as fs.ReadOptionsWithBuffer<Uint8Array>;
  if (!ArrayBuffer.isView(buffer)) return io.unsupported("read buffer");
  return [buffer, range];
}

export function fileRead(io: Session, args: unknown[]) {
  const [buffer, ...params] = readArgs(io, args);
  if (!ArrayBuffer.isView(buffer)) return io.unsupported("file.read buffer");
  return { buffer, bytes: byteView(buffer), ...byteRange(io, buffer, params) };
}

export async function fileVector(io: Session, op: "readv" | "writev", fd: number, args: unknown[],
  live: () => Promise<{ bytesRead: number } | { bytesWritten: number }>) {
  const { input, buffer, read } = transfer(io, op, [fd, ...args]);
  const result = await io.call("file." + op, input, async () => {
    const value = await live();
    return "bytesRead" in value ? Buffer.concat(read!, value.bytesRead) : value.bytesWritten;
  });
  return read ? { bytesRead: restore(io, read, result), buffers: buffer } : { bytesWritten: result, buffers: buffer };
}

export class Descriptors {
  private readonly open = new Set<number>();
  private readonly live = new Set<number>();
  private disposed = false;

  get size() { return this.open.size; }
  owns(fd: number) { return this.open.has(fd); }

  dispose() {
    this.disposed = true;
    for (const fd of this.live) fs.closeSync(fd);
  }

  call(io: Session, key: string, args: unknown[], invoke: (params: unknown[]) => unknown, codec?: IOCodec<unknown>) {
    const name = "fs." + key;
    const op = key.replace(/Sync$/, "");
    const sync = key !== op;
    const callback = sync ? undefined : args.pop();
    if (!sync && typeof callback !== "function") throw new TypeError("Expected file callback");
    const fd = args[0];
    if (op !== "open") {
      if (typeof fd !== "number" || !this.open.has(fd)) return io.unsupported(name);
      if (op === "close") {
        if (args.length !== 1) return io.unsupported(name);
        this.open.delete(fd);
      }
    }
    if (!sync && op === "read") args = [fd, ...readArgs(io, args.slice(1))];
    const move = ["read", "write", "readv", "writev"].includes(op) ? transfer(io, op, args) : undefined;
    const input = move?.input ?? args;
    const run = (params: unknown[]) => {
      if (op === "close") this.live.delete(fd as number);
      return invoke(params);
    };
    const capture = (value: unknown) => {
      if (op === "open") {
        if (this.disposed) fs.closeSync(value as number);
        else this.live.add(value as number);
      }
      return move?.read ? Buffer.concat(move.read, value as number) : value;
    };
    const deliver = (value: unknown) => {
      if (op === "open") {
        if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0 || this.open.has(value)) {
          return io.unsupported(name);
        }
        this.open.add(value);
      }
      return move?.read ? restore(io, move.read, value) : value;
    };
    if (typeof callback !== "function") return deliver(io.sync(name, input, () => capture(run(args)), digest, codec));
    const result = io.call(name, input, () => new Promise((resolve, reject) => {
      run([...args, (error: unknown, value: unknown) => error ? reject(error) : resolve(capture(value))]);
    }), codec);
    io.callback(() => result.then(deliver).then(value => {
      if (move) return callback(null, value, move.buffer);
      return value === undefined ? callback(null) : callback(null, value);
    }, error => move ? callback(error, 0, move.buffer) : callback(error)));
  }
}
