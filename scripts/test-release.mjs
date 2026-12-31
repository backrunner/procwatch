import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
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
  if (process.platform !== "win32") testUnixInstaller();
  execFileSync(process.execPath, ["scripts/test-cli.mjs", binary], { stdio: "inherit", timeout: 90000 });
  execFileSync(process.execPath, ["scripts/test-lifecycle.mjs", binary], { stdio: "inherit", timeout: 180000 });
  execFileSync(process.execPath, ["scripts/test-supervision.mjs", binary], { stdio: "inherit", timeout: 180000 });
  execFileSync(process.execPath, ["scripts/test-npm-release.mjs", archive], { stdio: "inherit", timeout: 180000 });
  console.log(`Exercised ${archive}`);
} finally {
  rmSync(root, { recursive: true, force: true });
}

function testUnixInstaller() {
  const prefix = path.join(root, "test install");
  const bin = path.join(prefix, "bin");
  const lib = path.join(prefix, "lib", "procwatch");
  const previous = path.join(prefix, "linked-wrapper.js");
  mkdirSync(bin, { recursive: true });
  writeFileSync(previous, "previous wrapper");
  symlinkSync(previous, path.join(bin, "procwatch"));
  const checksum = path.join(prefix, "checksums.txt");
  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  writeFileSync(checksum, `${digest}  ${path.basename(archive)}\n`);
  writeFileSync(path.join(bin, "curl"), `#!/bin/sh
set -eu
case "$2" in
  *-checksums.txt) cp "$TEST_CHECKSUM" "$4" ;;
  *.tar.gz) cp "$TEST_ARCHIVE" "$4" ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
  const installer = process.platform === "darwin" ? "scripts/install-macos.sh" : "scripts/install-linux.sh";
  const env = {
    ...process.env, PATH: `${bin}:${process.env.PATH}`, PROCWATCH_VERSION: `v${version}`,
    PROCWATCH_INSTALL_DIR: bin, PROCWATCH_LIB_DIR: lib, TEST_ARCHIVE: path.resolve(archive), TEST_CHECKSUM: checksum
  };
  execFileSync("sh", [installer], { env });
  assert.equal(readFileSync(previous, "utf8"), "previous wrapper", "install must preserve a linked wrapper");
  assert.equal(execFileSync(path.join(bin, "procwatch"), ["--version"], { encoding: "utf8" }).trim(), `procwatch ${version}`);
  assert.ok(existsSync(path.join(lib, "node-support", "config-loader.js")));
  assert.ok(existsSync(path.join(lib, "cluster-shim", "index.js")));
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
