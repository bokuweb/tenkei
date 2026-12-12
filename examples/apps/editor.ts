export type Edit = Readonly<{ clock: number; author: number; title: string }>;

export class SharedTitle {
  #author: number;
  #current: Edit = { clock: 0, author: 0, title: "" };

  constructor(author: number) {
    this.#author = author;
  }

  get title() {
    return this.#current.title;
  }

  write(title: string): Edit {
    this.#current = Object.freeze({ clock: this.#current.clock + 1, author: this.#author, title });
    return this.#current;
  }

  receive(edit: Edit) {
    const { clock, author } = this.#current;
    if (edit.clock > clock || (edit.clock === clock && edit.author > author)) {
      this.#current = edit;
    }
  }
}
