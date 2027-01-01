import { appendFileSync } from "node:fs";
import type { TestEvent } from "node:test/reporters";
import { tap } from "node:test/reporters";

/** A failure outside a law. `framework` checks the oracle and not the code. */
export type Failure = { test: string; message: string; kind: "test" | "framework" | "setup" };

async function* observations(source: AsyncIterable<TestEvent>) {
  const ordinary = process.env.TENKEI_GAP_ORDINARY_FILE === "true";
  const failures = process.env.TENKEI_ORACLE_EVENTS + ".failures";
  const fail = (failure: Failure) => appendFileSync(failures, JSON.stringify(failure) + "\n");
  for await (const event of source) {
    // A parent repeats the failure of its subtest. An error after a test ends has only a diagnostic.
    if (event.type === "test:fail" && !event.data.todo) {
      // A module that fails to load reports its own error, and a test wraps the one it threw.
      const error = event.data.details.error as Error & { failureType?: string };
      const { failureType, cause = error } = error;
      if (failureType !== "subtestsFailed") {
        const { name, message } = cause instanceof Error ? cause : { name: "", message: String(cause) };
        // Without isolation the failure of a module has the name of its file.
        fail({ test: event.data.name, message, kind: event.data.name === event.data.file ? "setup" : name === "OracleModelError" ? "framework" : "test" });
      }
    } else if (event.type === "test:diagnostic" && event.data.message.includes("generated asynchronous activity after the test ended")) {
      fail({ test: "", message: event.data.message, kind: "test" });
    }
    if (ordinary && (event.type === "test:pass" || event.type === "test:fail")) {
      const { name, line, column, skip, todo, details } = event.data;
      const error = "error" in details ? details.error : undefined;
      if (!skip && !todo && (!error || (error as { failureType?: string }).failureType === "testCodeFailure")) {
        const id = `test:${line}:${column}:${name}`;
        const record = { id, kind: error ? "failed" : "passed", checkpoint: name, difference: error?.message };
        appendFileSync(process.env.TENKEI_ORACLE_EVENTS!, JSON.stringify(record) + "\n");
      }
    }
    yield event;
  }
}

export default async function* reporter(source: AsyncIterable<TestEvent>) {
  yield* tap(observations(source));
}
