import { bindEsmComparison } from "./esm-instrumentation.ts";

export const compareEsmSite = bindEsmComparison(import.meta.url);
