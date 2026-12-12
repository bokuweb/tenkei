import * as bindings from "../target/tenkei-wasm/tenkei.js";

type Source = bindings.InitInput | Promise<bindings.InitInput>;
let pending: Promise<typeof bindings> | undefined;

export function load(source: () => Source | undefined) {
  pending ??= (async () => {
    const input = source();
    await bindings.default(input === undefined ? undefined : { module_or_path: input });
    return bindings;
  })().catch(error => {
    pending = undefined;
    throw error;
  });
  return pending;
}
