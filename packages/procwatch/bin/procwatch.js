#!/usr/bin/env node
import { createHash } from "node:crypto";
import { createWriteStream, existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { chmod, copyFile, mkdtemp, rename, rm } from "node:fs/promises";
import { get } from "node:https";
import { pipeline } from "node:stream/promises";
import { tmpdir } from "node:os";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const here = path.dirname(fileURLToPath(import.meta.url));
const packageRoot = path.resolve(here, "..");
const repoRoot = path.resolve(packageRoot, "../..");
const isWorkspace = packageRoot === path.join(repoRoot, "packages", "procwatch")
  && existsSync(path.join(repoRoot, "Cargo.toml"))
  && existsSync(path.join(repoRoot, "crates", "procwatch-cli", "Cargo.toml"));

try {
  const packageJson = JSON.parse(readFileSync(path.join(packageRoot, "package.json"), "utf8"));
  const forceRelease = process.env.PROCWATCH_RELEASE_VERSION || process.env.PROMON_RELEASE_VERSION;
  const releaseVersion = (forceRelease || packageJson.version).replace(/^v/, "");
  if (!/^\d+\.\d+\.\d+(?:-(?:alpha|beta)\.\d+)?$/.test(releaseVersion)) {
    throw new Error("invalid release version. Set PROCWATCH_RELEASE_VERSION to a tag such as v1.2.3 or 1.2.3-beta.1");
  }
  requestedChannel(releaseVersion);
  const localBinary = path.join(repoRoot, "target", "debug", process.platform === "win32" ? "procwatch.exe" : "procwatch");
  const useLocal = isWorkspace && !forceRelease && existsSync(localBinary);
  const loader = process.env.PROCWATCH_NODE_SUPPORT_LOADER || process.env.PROMON_NODE_SUPPORT_LOADER
    || resolveAsset("node-support", "config-loader.js", useLocal);
  const clusterShim = process.env.PROCWATCH_CLUSTER_SHIM || process.env.PROMON_CLUSTER_SHIM
    || resolveAsset("cluster-shim", "index.js", useLocal);
  const binary = useLocal ? localBinary : await ensureReleaseBinary(releaseVersion);
  const result = spawnSync(binary, process.argv.slice(2), {
    stdio: "inherit",
    env: { ...process.env, PROCWATCH_NODE_SUPPORT_LOADER: loader, PROCWATCH_CLUSTER_SHIM: clusterShim }
  });

  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
} catch (error) {
  console.error(`procwatch: ${error.message}`);
  process.exitCode = 1;
}

async function ensureReleaseBinary(version) {
  const target = targetTriple();
  const cacheDir = path.join(cacheRoot(), version, target);
  const binary = path.join(cacheDir, process.platform === "win32" ? "procwatch.exe" : "procwatch");
  if (existsSync(binary)) return binary;

  mkdirSync(cacheDir, { recursive: true });
  const archiveName = `procwatch-v${version}-${target}.${process.platform === "win32" ? "zip" : "tar.gz"}`;
  const repo = process.env.PROCWATCH_GITHUB_REPOSITORY || process.env.PROMON_GITHUB_REPOSITORY || "backrunner/procwatch";
  const base = `https://github.com/${repo}/releases/download/v${version}`;
  const tmp = await mkdtemp(path.join(tmpdir(), "procwatch-download-"));
  const archive = path.join(tmp, archiveName);
  try {
    await download(`${base}/${archiveName}`, archive);
    await verifyChecksum(`${base}/procwatch-v${version}-checksums.txt`, archiveName, archive);

    if (process.platform === "win32") {
      const unzip = spawnSync("powershell", ["-NoProfile", "-Command", `Expand-Archive -Force -LiteralPath '${archive.replaceAll("'", "''")}' -DestinationPath '${tmp.replaceAll("'", "''")}'`], { stdio: "inherit" });
      if (unzip.status !== 0) throw new Error("failed to extract Procwatch archive");
    } else {
      const tar = spawnSync("tar", ["-xzf", archive, "-C", tmp], { stdio: "inherit" });
      if (tar.status !== 0) throw new Error("failed to extract Procwatch archive");
    }

    const extracted = findExtractedBinary(tmp);
    await installBinary(extracted, binary);
    return binary;
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
}

function requestedChannel(version) {
  const explicit = process.env.PROCWATCH_CHANNEL || process.env.PROMON_CHANNEL;
  const actual = releaseChannel(version);
  if (!explicit) return actual;

  const normalized = explicit === "latest" ? "stable" : explicit;
  if (!["stable", "beta", "alpha"].includes(normalized)) {
    throw new Error(`unsupported Procwatch channel: ${explicit}`);
  }
  if (normalized !== actual) {
    throw new Error(
      `PROCWATCH_CHANNEL=${explicit} does not match procwatch@${version}; use procwatch@${explicit === "stable" ? "latest" : explicit} or set PROCWATCH_RELEASE_VERSION for testing`
    );
  }
  return normalized;
}

function releaseChannel(version) {
  if (version.includes("-alpha.")) return "alpha";
  if (version.includes("-beta.")) return "beta";
  return "stable";
}

function targetTriple() {
  const arch = normalizeArch(process.arch);
  if (process.platform === "darwin") return `${arch}-apple-darwin`;
  if (process.platform === "linux") return `${arch}-unknown-linux-gnu`;
  if (process.platform === "win32" && arch === "x86_64") return `${arch}-pc-windows-msvc`;
  throw new Error(`unsupported platform: ${process.platform}/${process.arch}`);
}

function normalizeArch(arch) {
  if (arch === "arm64") return "aarch64";
  if (arch === "x64") return "x86_64";
  throw new Error(`unsupported architecture: ${arch}`);
}

function cacheRoot() {
  if (process.env.PROCWATCH_CACHE_DIR) return process.env.PROCWATCH_CACHE_DIR;
  if (process.env.PROMON_CACHE_DIR) return process.env.PROMON_CACHE_DIR;
  if (process.platform === "darwin") return path.join(process.env.HOME || tmpdir(), "Library", "Caches", "procwatch", "bin");
  if (process.platform === "win32") return path.join(process.env.LOCALAPPDATA || tmpdir(), "procwatch", "Cache", "bin");
  return path.join(process.env.XDG_CACHE_HOME || path.join(process.env.HOME || tmpdir(), ".cache"), "procwatch", "bin");
}

function resolveAsset(name, file, useLocal) {
  const workspace = path.join(repoRoot, "packages", name, "dist", file);
  const vendor = path.join(packageRoot, "vendor", name, file);
  if (useLocal && existsSync(workspace)) return workspace;
  if (existsSync(vendor)) return vendor;
  if (isWorkspace && existsSync(workspace)) return workspace;
  throw new Error(`required runtime asset is missing: ${vendor}`);
}

function download(url, dest) {
  return new Promise((resolve, reject) => {
    get(url, (response) => {
      if (response.statusCode && response.statusCode >= 300 && response.statusCode < 400 && response.headers.location) {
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

async function verifyChecksum(url, archiveName, archive) {
  const checksumFile = path.join(path.dirname(archive), "checksums.txt");
  await download(url, checksumFile);
  const expected = readFileSync(checksumFile, "utf8")
    .split(/\r?\n/)
    .map((line) => line.trim().split(/\s+/))
    .find((parts) => parts.includes(archiveName))?.[0];
  if (!expected) throw new Error(`checksum missing for ${archiveName}`);
  const actual = createHash("sha256").update(readFileSync(archive)).digest("hex");
  if (actual !== expected) throw new Error(`checksum mismatch for ${archiveName}`);
}

function findExtractedBinary(root) {
  const file = process.platform === "win32" ? "procwatch.exe" : "procwatch";
  const candidates = [
    path.join(root, file),
    path.join(root, "bin", file)
  ];
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    candidates.push(path.join(root, entry.name, file));
    candidates.push(path.join(root, entry.name, "bin", file));
  }
  const found = candidates.find(existsSync);
  if (!found) throw new Error("Procwatch binary missing from release archive");
  return found;
}

async function installBinary(source, destination) {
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
