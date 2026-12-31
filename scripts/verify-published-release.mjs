import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

const version = JSON.parse(readFileSync("packages/procwatch/package.json", "utf8")).version;
const repository = process.env.GITHUB_REPOSITORY || "backrunner/procwatch";
const files = [
  "x86_64-unknown-linux-gnu.tar.gz", "aarch64-unknown-linux-gnu.tar.gz",
  "x86_64-apple-darwin.tar.gz", "aarch64-apple-darwin.tar.gz", "x86_64-pc-windows-msvc.zip"
].map((target) => `procwatch-v${version}-${target}`);
const checksum = `procwatch-v${version}-checksums.txt`;
const temp = mkdtempSync(path.join(tmpdir(), "procwatch-publish-"));
try {
  execFileSync("gh", ["release", "download", `v${version}`, "--repo", repository, "--dir", temp,
    ...[...files, checksum].flatMap((file) => ["--pattern", file])], { stdio: "inherit" });
  const entries = readFileSync(path.join(temp, checksum), "utf8").trim().split(/\r?\n/)
    .map((line) => line.trim().split(/\s+/));
  for (const file of files) {
    const expected = entries.find((entry) => entry[1] === file)?.[0];
    const actual = createHash("sha256").update(readFileSync(path.join(temp, file))).digest("hex");
    assert.equal(actual, expected, `missing or invalid checksum for ${file}`);
  }
  console.log(`Verified all five published artifacts for v${version}`);
} finally {
  rmSync(temp, { recursive: true, force: true });
}
