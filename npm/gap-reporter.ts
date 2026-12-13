import { appendFileSync } from "node:fs";
import type { TestEvent } from "node:test/reporters";
import { tap } from "node:test/reporters";

async function* observations(source: AsyncIterable<TestEvent>) {
  for await (const event of source) {
    if (event.type === "test:pass" || event.type === "test:fail") {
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
