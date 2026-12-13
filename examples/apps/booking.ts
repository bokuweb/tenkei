export class BookingSlot {
  #owner = "";

  get owner() {
    return this.#owner;
  }

  async reserve(guest: string, authorization: Promise<void>) {
    if (!guest) throw new Error("Guest is required");
    await authorization;
    if (this.#owner) return "busy";
    this.#owner = guest;
    return "reserved";
  }

  cancel(guest: string) {
    if (!guest || guest !== this.#owner) return "denied";
    this.#owner = "";
    return "cancelled";
  }
}
