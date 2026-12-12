import { bindEsmMutations } from "./esm-instrumentation.ts";

export const {
  compareEsmSite, negateEsmSite, booleanEsmSite, logicalEsmSite, logicalValue,
} = bindEsmMutations(import.meta.url);
