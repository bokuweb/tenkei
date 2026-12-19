const { default: create } = await import(process.argv[2] === "limitA" ? "limitA" : "limitB");
const input = [1, 2];
Object.defineProperty(input, 1, { get() { throw new Error("read"); } });
await create(1).map(input, () => { throw new Error("job"); }).catch(error => console.log("caught", error.message));
