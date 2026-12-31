import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const archive = process.argv[2];
assert.ok(archive, "archive path required");
const version = JSON.parse(readFileSync("packages/procwatch/package.json", "utf8")).version;
const root = mkdtempSync(path.join(os.tmpdir(), "procwatch-release-test-"));
try {
  if (archive.endsWith(".zip")) {
    execFileSync("powershell", ["-NoProfile", "-Command", `Expand-Archive -Force -LiteralPath '${archive.replaceAll("'", "''")}' -DestinationPath '${root.replaceAll("'", "''")}'`], { stdio: "inherit" });
  } else {
    execFileSync("tar", ["-xzf", archive, "-C", root], { stdio: "inherit" });
  }
  const binaryName = process.platform === "win32" ? "procwatch.exe" : "procwatch";
  const binary = find(root, binaryName);
  assert.ok(binary, `missing ${binaryName} in ${archive}`);
  assert.ok(existsSync(find(root, "config-loader.js")), "missing config loader asset");
  assert.ok(existsSync(find(root, "index.js")), "missing cluster shim asset");
  const output = execFileSync(binary, ["--version"], { encoding: "utf8" }).trim();
  assert.equal(output, `procwatch ${version}`);
  execFileSync(process.execPath, ["scripts/test-lifecycle.mjs", binary], { stdio: "inherit", timeout: 180000 });
  execFileSync(process.execPath, ["scripts/test-supervision.mjs", binary], { stdio: "inherit", timeout: 180000 });
  execFileSync(process.execPath, ["scripts/test-npm-release.mjs", archive], { stdio: "inherit", timeout: 180000 });
  console.log(`Exercised ${archive}`);
} finally {
  rmSync(root, { recursive: true, force: true });
}

function find(root, filename) {
  const stack = [root];
  while (stack.length) {
    const current = stack.pop();
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const full = path.join(current, entry.name);
      if (entry.name === filename) return full;
      if (entry.isDirectory()) stack.push(full);
    }
  }
  return undefined;
}
