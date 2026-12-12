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
    if (this.hasPorts || Reflect.get(buffer, "growable") || this.owners.has(buffer)) {
      throw new TypeError("Expected a fixed shared buffer owned by one worker without message ports");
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
    return [data, this.previous];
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
    const sizes = this.buffers.map(buffer => buffer.byteLength);
    const bytes = events.sync("memory", [name, sizes], () => this.snapshot());
    if (!Array.isArray(bytes) || bytes.length !== sizes.length ||
      !sizes.every((size, index) => bytes[index] instanceof Uint8Array && bytes[index].byteLength === size)) {
      return io.unsupported("invalid shared worker snapshot");
    }
    if (!live) {
      const targets = this.buffers.map(buffer => Buffer.from(buffer));
      if (targets.some((target, i) => !target.equals(this.previous[i]))) {
        throw new IOReplayError("drift", "Worker memory changed between messages");
      }
      targets.forEach((target, i) => target.set(bytes[i]));
    }
    this.previous = bytes;
  }

  close() {
    for (const buffer of this.buffers) this.owners.delete(buffer);
  }
}
