export type SaveRequest = {
  operationId: string;
  expectedRevision: number;
  name: string;
};

type Head = { name: string; revision: number; version: number };
type Receipt = { request: SaveRequest; revision: number };

export type Observation = Head & {
  status: number;
  responseRevision: number | null;
  code: string;
  auditCount: number;
};

export class Playbook {
  #head: Head = { name: "Initial", revision: 1, version: 1 };
  #receipts = new Map<string, Receipt>();
  #canSave = true;
  #auditCount = 0;
  readonly #allowRevokedReplay: boolean;

  constructor(allowRevokedReplay: boolean) {
    this.#allowRevokedReplay = allowRevokedReplay;
  }

  initialObservation(): Observation {
    return this.#observe(0, "", null);
  }

  revoke(): Observation {
    this.#canSave = false;
    return this.#observe(204, "", null);
  }

  save(request: SaveRequest): Observation {
    const receipt = this.#receipts.get(request.operationId);

    if (!this.#canSave && !(this.#allowRevokedReplay && receipt)) {
      return this.#observe(403, "FORBIDDEN", null);
    }

    if (receipt) {
      const sameRequest =
        receipt.request.expectedRevision === request.expectedRevision &&
        receipt.request.name === request.name;
      return sameRequest
        ? this.#observe(200, "", receipt.revision)
        : this.#observe(409, "OPERATION_MISMATCH", null);
    }

    if (request.expectedRevision !== this.#head.revision) {
      return this.#observe(409, "CONFLICT", null);
    }

    if (request.name !== this.#head.name) {
      this.#head = {
        name: request.name,
        revision: this.#head.revision + 1,
        version: this.#head.version + 1,
      };
    }

    this.#receipts.set(request.operationId, { request, revision: this.#head.revision });
    this.#auditCount += 1;
    return this.#observe(200, "", this.#head.revision);
  }

  #observe(status: number, code: string, responseRevision: number | null): Observation {
    return { ...this.#head, status, code, responseRevision, auditCount: this.#auditCount };
  }
}
