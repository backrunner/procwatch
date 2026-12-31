import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createWriteStream, existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { chmod, copyFile, mkdtemp, rename, rm } from "node:fs/promises";
import { get } from "node:https";
import { pipeline } from "node:stream/promises";
import path from "node:path";
import { tmpdir } from "node:os";

import { assertChannelMatchesVersion } from "./channel.js";
import { archiveFileName, binaryName, cacheRoot, targetTriple } from "./platform.js";

export interface DownloadBinaryOptions {
  version: string;
  repository?: string;
  cacheDir?: string;
}

export async function downloadBinary(options: DownloadBinaryOptions): Promise<string> {
  const version = options.version.replace(/^v/, "");
  if (!/^\d+\.\d+\.\d+(?:-(?:alpha|beta)\.\d+)?$/.test(version)) {
    throw new Error("invalid release version. Expected a tag such as v1.2.3 or 1.2.3-beta.1");
  }
  assertChannelMatchesVersion(
    process.env.PROCWATCH_CHANNEL || process.env.PROMON_CHANNEL,
    version
  );
  const repository =
    options.repository ||
    process.env.PROCWATCH_GITHUB_REPOSITORY ||
    process.env.PROMON_GITHUB_REPOSITORY ||
    "backrunner/procwatch";
  const triple = targetTriple();
  const root = options.cacheDir || cacheRoot();
  const binaryPath = path.join(root, version, triple, binaryName());
  if (existsSync(binaryPath)) return binaryPath;

  mkdirSync(path.dirname(binaryPath), { recursive: true });
  const archive = archiveFileName(version, triple);
  const base = `https://github.com/${repository}/releases/download/v${version}`;
  const tempDir = await mkdtemp(path.join(tmpdir(), "procwatch-download-"));
  const archivePath = path.join(tempDir, archive);

  try {
    await download(`${base}/${archive}`, archivePath);
    await verifyChecksum(
      `${base}/procwatch-v${version}-checksums.txt`,
      archive,
      archivePath
    );
    extractArchive(archivePath, tempDir);

    const extracted = findExtractedBinary(tempDir);
    await installBinary(extracted, binaryPath);
    return binaryPath;
  } finally {
    await rm(tempDir, { recursive: true, force: true });
  }
}

function extractArchive(archivePath: string, outputDir: string): void {
  if (process.platform === "win32") {
    const result = spawnSync(
      "powershell",
      ["-NoProfile", "-Command", `Expand-Archive -Force -LiteralPath '${archivePath.replaceAll("'", "''")}' -DestinationPath '${outputDir.replaceAll("'", "''")}'`],
      { stdio: "inherit" }
    );
    if (result.status !== 0) {
      throw new Error("failed to extract Procwatch archive");
    }
    return;
  }

  const result = spawnSync("tar", ["-xzf", archivePath, "-C", outputDir], {
    stdio: "inherit"
  });
  if (result.status !== 0) {
    throw new Error("failed to extract Procwatch archive");
  }
}

function download(url: string, dest: string): Promise<void> {
  return new Promise((resolve, reject) => {
    get(url, (response) => {
      if (
        response.statusCode &&
        response.statusCode >= 300 &&
        response.statusCode < 400 &&
        response.headers.location
      ) {
        response.resume();
        download(new URL(response.headers.location, url).href, dest).then(resolve, reject);
        return;
      }
      if (response.statusCode !== 200) {
        response.resume();
        reject(new Error(`download failed ${response.statusCode}: ${url}`));
        return;
      }
      pipeline(response, createWriteStream(dest)).then(resolve, reject);
    }).on("error", reject);
  });
}

async function verifyChecksum(
  checksumUrl: string,
  archiveName: string,
  archivePath: string
): Promise<void> {
  const checksumPath = path.join(path.dirname(archivePath), "checksums.txt");
  await download(checksumUrl, checksumPath);
  const expected = readFileSync(checksumPath, "utf8")
    .split(/\r?\n/)
    .map((line) => line.trim().split(/\s+/))
    .find((parts) => parts.includes(archiveName))?.[0];
  if (!expected) {
    throw new Error(`checksum missing for ${archiveName}`);
  }

  const actual = createHash("sha256")
    .update(readFileSync(archivePath))
    .digest("hex");
  if (actual !== expected) {
    throw new Error(`checksum mismatch for ${archiveName}`);
  }
}

function findExtractedBinary(root: string): string {
  const file = binaryName();
  const candidates = [path.join(root, file), path.join(root, "bin", file)];
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    candidates.push(path.join(root, entry.name, file));
    candidates.push(path.join(root, entry.name, "bin", file));
  }
  const found = candidates.find(existsSync);
  if (!found) {
    throw new Error("Procwatch binary missing from release archive");
  }
  return found;
}

async function installBinary(source: string, destination: string): Promise<void> {
  const staging = await mkdtemp(path.join(path.dirname(destination), ".install-"));
  try {
    const candidate = path.join(staging, path.basename(destination));
    await copyFile(source, candidate);
    if (process.platform !== "win32") await chmod(candidate, 0o755);
    await rename(candidate, destination);
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
}
