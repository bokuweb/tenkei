import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    include: ["examples/todo.oracle.test.ts"],
  },
});
