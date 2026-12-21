#!/usr/bin/env node
process.argv.splice(2, 0, "oracle-gaps");
await import("./cli.js");
