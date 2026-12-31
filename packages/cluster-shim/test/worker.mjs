import { existsSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";

const testDir = process.env.WORKER_TEST_DIR;
if (testDir && existsSync(path.join(testDir, "fail-start"))) process.exit(42);

const server = http.createServer((_, response) => {
  response.end(process.env.PROCWATCH_WORKER_ID || "0");
});

server.listen(0, "127.0.0.1", () => {
  if (testDir) writeFileSync(path.join(testDir, "worker.pid"), String(process.pid));
});

function shutdown() {
  server.close(() => process.exit(0));
}

process.on("disconnect", shutdown);
process.on("SIGTERM", shutdown);

setInterval(() => {}, 1000);
