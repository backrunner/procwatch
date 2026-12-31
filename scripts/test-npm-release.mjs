import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const archive = path.resolve(process.argv[2]);
const version = JSON.parse(readFileSync("packages/procwatch/package.json", "utf8")).version;
const root = mkdtempSync(path.join(os.tmpdir(), "procwatch-npm's-test-"));
const run = (program, args, options = {}) => {
  const result = spawnSync(program, args, { encoding: "utf8", timeout: 60000, ...options });
  assert.equal(result.status, 0, `${program}: ${result.stderr}\n${result.stdout}`);
  return result;
};
try {
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  run(npm, ["pack", "--pack-destination", root], { cwd: "packages/procwatch", shell: process.platform === "win32" });
  const packed = readdirSync(root).find((file) => file.endsWith(".tgz"));
  run("tar", ["-xzf", path.join(root, packed), "-C", root]);
  const wrapper = path.join(root, "package", "bin", "procwatch.js");
  const preload = path.join(root, "mock-release.mjs");
  writeFileSync(preload, `
    import https from 'node:https';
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
      const response = Readable.from([readFileSync(url.endsWith('checksums.txt') ? process.env.TEST_CHECKSUM : process.env.TEST_ARCHIVE)]);
      response.statusCode = 200;
      response.headers = {};
      queueMicrotask(() => callback(response));
      return new EventEmitter();
    };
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
  const invoke = () => run(process.execPath, ["--import", preload, wrapper, "--version"], { env });
  assert.equal(invoke().stdout.trim(), `procwatch ${version}`);
  assert.equal(readdirSync(temp).length, 0, "successful downloads must clean up");
  assert.equal(invoke().stdout.trim(), `procwatch ${version}`);
  rmSync(env.PROCWATCH_CACHE_DIR, { recursive: true, force: true });
  writeFileSync(checksum, `${"0".repeat(64)}  ${path.basename(archive)}\n`);
  const invalid = spawnSync(process.execPath, ["--import", preload, wrapper, "--version"], { env, encoding: "utf8", timeout: 30000 });
  assert.notEqual(invalid.status, 0);
  assert.match(invalid.stderr, /checksum mismatch/);
  assert.equal(readdirSync(temp).length, 0, "failed downloads must clean up");
  console.log("Packed npm download/cache/checksum checks passed");
} finally {
  rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
