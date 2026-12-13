import oracle from "@tanstack/eslint-plugin-oracles";
import parser from "@typescript-eslint/parser";

export default [
  { files: ["examples/**/*.ts"], languageOptions: { parser } },
  oracle.configs.recommended,
  { ...oracle.configs.production, files: ["examples/todo.ts"] },
];
