export class OptimisticTask {
  #saved: string;
  #sequence = 0;
  #pending = new Map<number, string>();

  constructor(title: string) {
    this.#saved = title;
  }

  rename(title: string) {
    const id = ++this.#sequence;
    this.#pending.set(id, title);
    return id;
  }

  settle(id: number, accepted: boolean) {
    const title = this.#pending.get(id);
    if (title === undefined) return;
    if (accepted) {
      this.#saved = title;
      for (const earlier of this.#pending.keys()) {
        if (earlier < id) this.#pending.delete(earlier);
      }
    }
    this.#pending.delete(id);
  }

  view() {
    const title = [...this.#pending.values()].at(-1) ?? this.#saved;
    return { title, pending: this.#pending.size };
  }
}
