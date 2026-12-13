import { Serializer } from "node:v8";
import type { Session } from "./io-session.ts";
import { IOReplayError } from "./io-error.ts";
import type { Channel } from "./node-channel.ts";

export class WorkerMemory {
  private readonly owners: WeakSet<SharedArrayBuffer>;
  private readonly buffers: SharedArrayBuffer[] = [];
  private previous: Uint8Array[] = [];
  private hasPorts = false;

  constructor(owners: WeakSet<SharedArrayBuffer>) {
    this.owners = owners;
  }

  private identify(buffer: SharedArrayBuffer) {
    const known = this.buffers.indexOf(buffer);
    if (known >= 0) return known;
    if (this.hasPorts || this.owners.has(buffer)) {
      throw new TypeError("Expected a shared buffer owned by one worker without message ports");
    }
    this.owners.add(buffer);
    return this.buffers.push(buffer) - 1;
  }

  encode(graph: unknown, ports: boolean) {
    if (ports) this.ports();
    const encoder = new Serializer();
    Object.assign(encoder, { _getSharedArrayBufferId: (buffer: SharedArrayBuffer) => this.identify(buffer) });
    encoder.writeHeader();
    encoder.writeValue(graph);
    const data = encoder.releaseBuffer();
    if (!this.buffers.length) return data;
    this.previous = this.snapshot();
    if (!this.buffers.some(buffer => buffer.growable)) return [data, this.previous];
    return [data, this.previous, this.buffers.map(buffer => buffer.growable ? buffer.maxByteLength : null)];
  }

  ports() {
    if (this.buffers.length) throw new IOReplayError("invalid", "Worker shared memory with transferred ports");
    this.hasPorts = true;
  }

  private snapshot() {
    return this.buffers.map(buffer => new Uint8Array(buffer).slice());
  }

  checkpoint<E extends [string, ...unknown[]]>(io: Session, events: Channel<E>, name: string, live: boolean) {
    if (!this.buffers.length) return;
    const current = live ? this.snapshot() : [];
    const previousSizes = this.previous.map(bytes => bytes.byteLength);
    const sizes = this.buffers.some(buffer => buffer.growable)
      ? events.sync("lengths", [name, previousSizes], () => current.map(bytes => bytes.byteLength))
      : previousSizes;
    if (!Array.isArray(sizes) || sizes.length !== this.buffers.length ||
      !this.buffers.every((buffer, i) => Number.isSafeInteger(sizes[i]) &&
        sizes[i] >= previousSizes[i] && sizes[i] <= buffer.maxByteLength)) {
      return io.unsupported("invalid shared worker lengths");
    }
    const bytes = events.sync("memory", [name, sizes], () => current);
    if (!Array.isArray(bytes) || bytes.length !== sizes.length ||
      !sizes.every((size, index) => bytes[index] instanceof Uint8Array && bytes[index].byteLength === size)) {
      return io.unsupported("invalid shared worker snapshot");
    }
    if (!live) {
      if (this.buffers.some((buffer, i) => !Buffer.from(buffer).equals(this.previous[i]))) {
        throw new IOReplayError("drift", "Worker memory changed between messages");
      }
      this.buffers.forEach((buffer, i) => {
        if (sizes[i] > buffer.byteLength) buffer.grow(sizes[i]);
        new Uint8Array(buffer).set(bytes[i]);
      });
    }
    this.previous = bytes;
  }

  close() {
    for (const buffer of this.buffers) this.owners.delete(buffer);
  }
}
