#!/usr/bin/env node
process.argv.splice(2, 0, "oracle-replay", "--vitest");
await import("./cli.js");
