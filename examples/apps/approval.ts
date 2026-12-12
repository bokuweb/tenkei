type Transition = { actor: string; to: "pending" | "approved" };

export class Approval {
  #history: Transition[] = [];
  #author: string;
  #reviewers: Set<string>;

  constructor(author: string, reviewers: string[]) {
    this.#author = author;
    this.#reviewers = new Set(reviewers);
  }

  get state() {
    return this.#history.at(-1)?.to ?? "draft";
  }

  apply(kind: "submit" | "approve", actor: string) {
    if (kind === "submit" && actor === this.#author && this.state === "draft") {
      this.#history.push({ actor, to: "pending" });
    } else if (kind === "approve" && actor !== this.#author && this.#reviewers.has(actor) && this.state === "pending") {
      this.#history.push({ actor, to: "approved" });
    } else {
      return this.view("denied");
    }
    return this.view("ok");
  }

  view(status = "ready") {
    return { state: this.state, status, events: this.#history.length };
  }
}
