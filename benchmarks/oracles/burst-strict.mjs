const { default: create } = await import(process.argv[2] === "limitA" ? "limitA" : "limitB");
const delay = Number(process.argv[3] ?? 0);
const input = [1, 2];
Object.defineProperty(input, 1, { get() { throw new Error("read"); } });
async function delayedFailure() {
  for (let i = 0; i < delay; i++) await new Promise(resolve => setImmediate(resolve));
  throw new Error("job");
}
const limit = create(1);
const gap = Number(process.argv[4] ?? 0);
if (gap) await limit(() => undefined);
for (let i = 0; i < gap; i++) await new Promise(resolve => setImmediate(resolve));
await limit.map(input, delay ? delayedFailure : () => { throw new Error("job"); })
  .catch(error => console.log("caught", error.message));
