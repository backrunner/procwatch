import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const archive = path.resolve(process.argv[2]);
const version = JSON.parse(readFileSync("packages/procwatch/package.json", "utf8")).version;
const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "procwatch-npm's-test-")));
const run = (program, args, options = {}) => {
  const result = spawnSync(program, args, { encoding: "utf8", timeout: 60000, ...options });
  assert.equal(result.status, 0, `${program}: ${result.stderr}\n${result.stdout}`);
  return result;
};
try {
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  run(npm, ["pack", "--pack-destination", process.platform === "win32" ? `"${root}"` : root], { cwd: "packages/procwatch", shell: process.platform === "win32" });
  const packed = readdirSync(root).find((file) => file.endsWith(".tgz"));
  assert.ok(packed, "npm pack did not produce a tarball");
  // GNU tar in Git Bash parses the drive letter in an absolute path as a host.
  run("tar", ["-xzf", packed], { cwd: root });
  const wrapper = path.join(root, "package", "bin", "procwatch.js");
  const preload = path.join(root, "mock-release.mjs");
  writeFileSync(preload, `
    import https from 'node:https';
    import childProcess from 'node:child_process';
    import fsp from 'node:fs/promises';
    import { readFileSync } from 'node:fs';
    import { Readable } from 'node:stream';
    import { EventEmitter } from 'node:events';
    import { syncBuiltinESMExports } from 'node:module';
    import path from 'node:path';
    const rename = fsp.rename;
    fsp.rename = async (source, target) => {
      if (path.dirname(path.dirname(source)) !== path.dirname(target)) {
        throw Object.assign(new Error('cross-device rename'), { code: 'EXDEV' });
      }
      return rename(source, target);
    };
    https.get = (url, callback) => {
      if (process.env.NO_DOWNLOAD) throw new Error('unexpected download');
      if (path.basename(url) !== path.basename(process.env.TEST_ARCHIVE)
          && !url.endsWith('-checksums.txt')) throw new Error('unexpected URL: ' + url);
      const response = Readable.from([readFileSync(url.endsWith('checksums.txt') ? process.env.TEST_CHECKSUM : process.env.TEST_ARCHIVE)]);
      response.statusCode = 200;
      response.headers = {};
      queueMicrotask(() => callback(response));
      return new EventEmitter();
    };
    if (process.env.CHECK_ASSETS) {
      childProcess.spawnSync = (binary, args, { env }) => {
        console.log(JSON.stringify([binary, env.PROCWATCH_NODE_SUPPORT_LOADER, env.PROCWATCH_CLUSTER_SHIM]));
        return { status: 0 };
      };
    }
    syncBuiltinESMExports();
  `);
  const checksum = path.join(root, "checksums.txt");
  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  writeFileSync(checksum, `${digest}  ${path.basename(archive)}\n`);
  const temp = path.join(root, "downloads");
  mkdirSync(temp);
  const env = { ...process.env, PROCWATCH_RELEASE_VERSION: version,
    PROCWATCH_CACHE_DIR: path.join(root, "cache"), TEST_ARCHIVE: archive, TEST_CHECKSUM: checksum,
    TMPDIR: temp, TMP: temp, TEMP: temp };
  delete env.PROCWATCH_CHANNEL;
  delete env.PROMON_CHANNEL;
  const args = ["--import", pathToFileURL(preload).href, wrapper, "--version"];
  const invoke = (overrides) => run(process.execPath, args, { env: { ...env, ...overrides } });
  const reject = (overrides, message) => {
    const result = spawnSync(process.execPath, args, { env: { ...env, ...overrides }, encoding: "utf8", timeout: 30000 });
    assert.equal(result.status, 1);
    assert.match(result.stderr, message);
    assert.doesNotMatch(result.stderr, /\n\s+at /, "expected wrapper failures should omit Node stack traces");
  };
  reject({ PROCWATCH_RELEASE_VERSION: "bad/version", NO_DOWNLOAD: "1" }, /invalid release version/);
  reject({ PROCWATCH_CHANNEL: "invalid", NO_DOWNLOAD: "1" }, /unsupported Procwatch channel/);
  assert.equal(invoke({ PROCWATCH_RELEASE_VERSION: `v${version}` }).stdout.trim(), `procwatch ${version}`);
  assert.equal(readdirSync(temp).length, 0, "successful downloads must clean up");
  assert.equal(invoke({ NO_DOWNLOAD: "1" }).stdout.trim(), `procwatch ${version}`);
  rmSync(env.PROCWATCH_CACHE_DIR, { recursive: true, force: true });
  writeFileSync(checksum, `${"0".repeat(64)}  ${path.basename(archive)}\n`);
  reject({}, /checksum mismatch/);
  assert.equal(readdirSync(temp).length, 0, "failed downloads must clean up");

  // A linked development wrapper must see newly built runtime assets even after npm pack.
  const workspace = path.join(root, "workspace");
  const development = path.join(workspace, "packages", "procwatch");
  cpSync(path.join(root, "package"), development, { recursive: true });
  const binary = path.join(workspace, "target", "debug", process.platform === "win32" ? "procwatch.exe" : "procwatch");
  const loader = path.join(workspace, "packages", "node-support", "dist", "config-loader.js");
  const shim = path.join(workspace, "packages", "cluster-shim", "dist", "index.js");
  for (const file of [binary, loader, shim, path.join(workspace, "Cargo.toml"), path.join(workspace, "crates/procwatch-cli/Cargo.toml")]) {
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, "");
  }
  const devEnv = { ...env, CHECK_ASSETS: "1", NO_DOWNLOAD: "1" };
  for (const prefix of ["PROCWATCH", "PROMON"]) {
    for (const key of ["RELEASE_VERSION", "NODE_SUPPORT_LOADER", "CLUSTER_SHIM"]) delete devEnv[`${prefix}_${key}`];
  }
  const dev = run(process.execPath, ["--import", pathToFileURL(preload).href, path.join(development, "bin/procwatch.js")], { env: devEnv });
  assert.deepEqual(JSON.parse(dev.stdout), [binary, loader, shim]);
  console.log("Packed npm download/cache/checksum checks passed");
} finally {
  rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
