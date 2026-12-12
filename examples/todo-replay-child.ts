import { parentPort, workerData } from "node:worker_threads";
import type { Json } from "../ts/index.ts";
import { TodoApp } from "./todo.ts";

const commands: Json[] = parentPort ? workerData : JSON.parse(process.argv[2]);
const app = new TodoApp();
const actual = commands.map((command) => app.dispatch(command));
if (parentPort) parentPort.postMessage(actual);
else process.stdout.write(JSON.stringify(actual));
