import { bindEsmMutations } from "./esm-instrumentation.ts";

export const { compareEsmSite, negateEsmSite, booleanEsmSite } = bindEsmMutations(import.meta.url);
