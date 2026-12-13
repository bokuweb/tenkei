import oracle from "@tanstack/eslint-plugin-oracles";

export default [
  oracle.configs.recommended,
  { ...oracle.configs.production, files: ["driver.js"] },
];
