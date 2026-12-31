import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

const binary = path.resolve(process.argv[2] ?? "target/debug/procwatch");
const root = mkdtempSync(path.join(process.env.PROCWATCH_TEST_TMPDIR ?? (process.platform === "win32" ? tmpdir() : "/tmp"), "pw-cli-"));
const options = {
  cwd: root, encoding: "utf8", timeout: 30000,
  env: { ...process.env, PROCWATCH_HOME: root, NO_COLOR: "1" },
};
const run = (args, success = true) => {
  const result = spawnSync(binary, args, options);
  assert.ifError(result.error);
  assert.equal(result.status === 0, success, `${args.join(" ")}\n${result.stderr}\n${result.stdout}`);
  return result.stdout;
};
const write = (name, text) => writeFileSync(path.join(root, name), text);
const json = (...args) => {
  const result = JSON.parse(run(["--json", ...args]));
  return result.payload ?? result;
};
const apps = () => json("ls").processes;
const app = { name: "web", script: "server.cjs", env: { PRIVATE_TEST: "never-in-text" } };
const config = "ecosystem.config.json";
try {
  assert.match(run(["--help"]), /Quick start/);
  assert.match(run(["start", "--help"]), /foreground/);
  run(["init"]);
  write(config, JSON.stringify({ apps: [app] }));
  run(["init"], false);
  assert.deepEqual(JSON.parse(readFileSync(path.join(root, config))), { apps: [app] });
  write("server.cjs", "console.log('running');setInterval(() => {}, 1000);");
  write("bad.json", JSON.stringify({ apps: [{ ...app, name: "partial" }, { name: "bad", script: "missing.cjs" }] }));
  write("custom.json", JSON.stringify({ procwatch: { home: "other" }, apps: [app] }));
  assert.equal(path.basename(json("doctor", "custom.json").procwatch_home), "other");
  assert.equal(JSON.parse(run(["--json", "logs", "-f"], false)).ok, false);
  for (const daemon of [false, true]) {
    if (daemon) run(["daemon", "start"]);
    else run(["start"]);
    for (const args of [["list"], ["ls"], ...(daemon ? [["daemon", "list"]] : [])]) {
      const output = run(args);
      assert.match(output, /Name\s+PID\s+Status.*CPU.*Memory/);
      assert.match(output, /web\s+\d+\s+running/);
      assert.doesNotMatch(output, /PRIVATE_TEST|never-in-text|\x1b/);
    }
    const first = apps()[0];
    assert.equal(first.exec_mode, "fork");
    assert.equal(first.instances, 1);
    run(["scale", "web", "0"], false);
    run(["scale", "web", "3"], false);
    assert.equal(apps()[0].pid, first.pid);
    assert.equal(JSON.parse(run(["start", "bad.json", "--json"], false)).ok, false);
    assert.deepEqual(apps().map(p => p.name), ["web"]);
    assert.match(run(["restart", "web"]), /^Restarted web pid=/);
    const next = apps()[0];
    assert.notEqual(next.pid, first.pid);
    assert.match(run(["reload", String(next.pid)]), /^Reloaded web pid=/);
    assert.match(run(["stop", "web"]), /^Stopped web pid=/);
    assert.equal(apps().length, 0);
    run(["restart", "web"], false);
    if (daemon) run(["daemon", "stop"]);
  }
  write("detached.json", JSON.stringify({ apps: [{ ...app, name: "detached" }] }));
  run(["start", "detached.json"]);
  run(["daemon", "start", config]);
  assert.deepEqual(apps().map(p => p.name), ["detached","web"]);
  run(["stop", "all"]);
  assert.equal(apps().length, 0);
  const pid = json("daemon", "status").pid;
  rmSync(path.join(root,"daemon","daemon.pid"));
  assert.equal(json("daemon", "status").pid, pid);
  assert.equal(json("daemon", "stop").stopped, pid);
  assert.equal(json("daemon", "status").running, false);
  console.log("CLI output, selectors and validation checks passed");
} finally {
  spawnSync(binary, ["daemon", "stop"], options);
  spawnSync(binary, ["stop", "all"], options);
  rmSync(root, { recursive: true, force: true, maxRetries: 5 });
}
