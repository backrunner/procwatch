import assert from "node:assert/strict";
import { execFile, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { setTimeout as delay } from "node:timers/promises";

const binary = path.resolve(process.argv[2]);
// Short paths also exercise Unix domain sockets within macOS's path limit.
const root = mkdtempSync(path.join(process.env.PROCWATCH_TEST_TMPDIR ?? (process.platform === "win32" ? tmpdir() : "/tmp"), "pw-test-"));
const env = { ...process.env, PROCWATCH_HOME: root };
for (const key of ["PROCWATCH_NODE_SUPPORT_LOADER", "PROMON_NODE_SUPPORT_LOADER", "PROCWATCH_CLUSTER_SHIM", "PROMON_CLUSTER_SHIM", "PROCWATCH_NODE_PATH", "PROMON_NODE_PATH", "PROCWATCH_ENV", "PROMON_ENV", "NODE_ENV"]) delete env[key];
const options = { cwd: root, env, encoding: "utf8", timeout: 30000 };
const command = (...args) => {
  const result = spawnSync(binary, ["--json", ...args], options);
  assert.equal(result.status, 0, `${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  const data = JSON.parse(result.stdout);
  assert.notEqual(data.ok, false, JSON.stringify(data));
  return data.payload ?? data;
};
const processes = () => command("list").processes;
const config = (name, apps, extension = "json") => {
  const file = path.join(root, `ecosystem.config.${name}.${extension}`);
  const value = JSON.stringify({ apps });
  writeFileSync(file, extension === "cjs" ? `module.exports = ${value};` : value);
  return file;
};
const waitUntil = async (description, predicate) => {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (predicate()) return;
    await delay(100);
  }
  throw new Error(`timed out: ${description}`);
};
const logContains = (name, value) => {
  try { return readFileSync(path.join(root, "logs", name, "out.log"), "utf8").includes(value); }
  catch { return false; }
};

try {
  writeFileSync(path.join(root, "server.cjs"), `
    const http = require('node:http');
    http.createServer((_, res) => res.end('ok')).listen(0, () => console.log('ready'));
    setInterval(() => console.log('tick'), 50);
  `);
  writeFileSync(path.join(root, "typed.ts"), "const name: string = 'typed-ready'; console.log(name); setInterval(() => {}, 1000);");
  writeFileSync(path.join(root, "crash.cjs"), "setTimeout(() => process.exit(1), 200);");
  writeFileSync(path.join(root, "package.json"), JSON.stringify({ scripts: { start: "node server.cjs" } }));
  const basic = config("ecosystem", [{ name: "basic", script: "server.cjs" }], "cjs");
  command("validate", basic);
  assert.notEqual(spawnSync(binary, ["validate", "does-not-exist.json"], options).status, 0);
  command("start", basic);
  await waitUntil("standalone app ready", () => logContains("basic", "ready"));
  const first = processes()[0];
  assert.equal(first.status, "running");
  command("stop", String(first.pid));
  assert.equal(processes().length, 0);

  command("daemon", "start", basic);
  assert.equal(command("daemon", "ping").pong, true);
  const extra = config("ecosystem.extra", [
    { name: "typed", script: "typed.ts", node_args: ["--experimental-strip-types"] },
    { name: "package-script", package_script: "start", package_manager: "npm" },
    { name: "crasher", script: "crash.cjs" }
  ]);
  command("start", extra);
  await waitUntil("TypeScript ready", () => logContains("typed", "typed-ready"));
  await waitUntil("npm script ready", () => logContains("package-script", "ready"));
  await waitUntil("default autorestart", () => processes().some((p) => p.name === "crasher" && p.restart_count >= 1));
  command("stop", "crasher");
  await delay(1200);
  assert.ok(!processes().some((p) => p.name === "crasher"), "stop must not race with reconciliation");

  const concurrent = config("ecosystem.concurrent", [{ name: "concurrent", script: "server.cjs" }]);
  const replies = await Promise.all([0, 1].map(() => promisify(execFile)(binary, ["--json", "start", concurrent], options)));
  const pids = replies.map((reply) => JSON.parse(reply.stdout).payload.started[0].pid);
  assert.equal(pids[0], pids[1], "concurrent starts must share one managed process");
  command("stop", "concurrent");

  const cluster = config("ecosystem.cluster", [{ name: "cluster", script: "server.cjs", exec_mode: "cluster", instances: 2 }]);
  command("start", cluster);
  await waitUntil("cluster ready", () => logContains("cluster", "ready"));
  const clusterProcess = () => processes().find((p) => p.name === "cluster");
  const clusterPid = clusterProcess().pid;
  assert.equal(clusterProcess().exec_mode, "cluster");
  assert.equal(clusterProcess().instances, 2);
  const changed = config("ecosystem.changed", [
    { name: "cluster", script: "server.cjs", exec_mode: "cluster", instances: 2, env: { NEW_ENV: "yes" } }
  ]);
  const refused = spawnSync(binary, ["--json", "reload", changed], options);
  assert.notEqual(refused.status, 0);
  assert.match(JSON.parse(refused.stdout).error, /restart/i);
  assert.equal(clusterProcess().command.env.NEW_ENV, undefined);
  command("scale", "cluster", "1");
  command("reload", cluster); // The config still specifies the initial count.
  assert.equal(clusterProcess().pid, clusterPid);
  assert.equal(JSON.parse(clusterProcess().command.args[1]).instances, 1);
  assert.equal(clusterProcess().instances, 1);

  const invalid = config("ecosystem.invalid", [{ name: "bad", script: "missing.cjs" }]);
  const failed = spawnSync(binary, ["--json", "start", invalid], options);
  assert.notEqual(failed.status, 0, "JSON daemon errors must return failure");
  assert.equal(JSON.parse(failed.stdout).ok, false);

  command("daemon", "stop");
  assert.equal(processes().length, 0);
  command("daemon", "start", basic);
  const restored = new Set(processes().map((p) => p.name));
  for (const name of ["basic", "typed", "package-script", "cluster"]) assert.ok(restored.has(name), `restore ${name}`);
  assert.equal(JSON.parse(clusterProcess().command.args[1]).instances, 1, "restore scaled worker count");
  command("stop", "all");
  await delay(1200);
  assert.equal(processes().length, 0);
  command("daemon", "stop");
  command("daemon", "stop");
  console.log(`Lifecycle checks passed on ${process.platform}/${process.arch}`);
} catch (error) {
  try { console.error(readFileSync(path.join(root, "daemon/daemon.log"), "utf8")); } catch {}
  throw error;
} finally {
  spawnSync(binary, ["daemon", "stop"], options);
  spawnSync(binary, ["stop", "all"], options);
  rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
