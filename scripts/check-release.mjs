import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const packages = ["procwatch", "node-support", "cluster-shim"];
const versions = packages.map((name) => JSON.parse(readFileSync(`packages/${name}/package.json`, "utf8")).version);
const version = versions[0];
const cargoVersion = readFileSync("Cargo.toml", "utf8").match(/^version = "([^"]+)"$/m)?.[1];
assert.ok(/^\d+\.\d+\.\d+(?:-(?:alpha|beta)\.\d+)?$/.test(version), `unsupported release version: ${version}`);
assert.ok(versions.every((value) => value === version), "Node package versions must match");
assert.equal(cargoVersion, version, "Cargo and npm versions must match");
const tag = process.argv[2];
if (tag) assert.equal(tag, `v${version}`, "release tag must match package versions");
const channel = version.includes("-alpha.") ? "alpha" : version.includes("-beta.") ? "beta" : "latest";
if (process.argv[3]) assert.equal(process.argv[3], channel, "npm dist-tag must match the release channel");
console.log(`Validated procwatch ${version} (${channel})`);
