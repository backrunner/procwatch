# Release Channels

Procwatch uses SemVer tags and npm dist-tags:

- Stable: `v1.2.3`, npm `latest`.
- Beta: `v1.2.3-beta.1`, npm `beta`.
- Alpha: `v1.2.3-alpha.1`, npm `alpha`.

The npm wrapper resolves the package version to the matching GitHub Release tag, downloads the platform archive, verifies `procwatch-v<version>-checksums.txt`, caches the native binary, and executes it.

The wrapper accepts `PROCWATCH_CHANNEL` / `PROMON_CHANNEL` as a guard for `stable`, `beta`, or `alpha`. The selected channel must match the resolved version. For release smoke testing, `PROCWATCH_RELEASE_VERSION` / `PROMON_RELEASE_VERSION` accepts an exact version with or without the leading `v`, such as `v1.2.3-beta.1`. This override forces a release binary even inside a development checkout.

Without a version override, the linked development wrapper uses the workspace debug binary when present and prefers freshly built runtime assets in `packages/*/dist` over previously packaged vendor copies. The installed npm package uses its own vendor assets.

GitHub Release archives include the native `procwatch` binary plus runtime JavaScript assets under `lib/procwatch`. Direct installers copy these assets next to the install prefix so JavaScript ecosystem config loading and cluster mode work without the npm wrapper.

Direct release-binary installers:

- macOS: `scripts/install-macos.sh`
- Linux: `scripts/install-linux.sh`
- Windows: `scripts/install-windows.ps1`

Direct installers request the latest stable GitHub release by default. To use a prerelease, set `PROCWATCH_VERSION` to a tag from [GitHub Releases](https://github.com/backrunner/procwatch/releases) and check that the target archive is listed. Earlier releases may include only a subset of the current matrix. On Unix, installation replaces the `procwatch` link itself if one exists, preserving the linked file.

The published npm package must also include the Node-side runtime assets Procwatch needs at execution time:

- `vendor/node-support/config-loader.js`
- `vendor/node-support/package-json.js`
- `vendor/node-support/protocol.js`
- `vendor/cluster-shim/index.js`

`packages/procwatch/scripts/sync-assets.mjs` populates these assets before `npm pack` and `npm publish`.

Release assets currently expected by npm publishing and direct installers:

- `procwatch-v<version>-aarch64-apple-darwin.tar.gz`
- `procwatch-v<version>-x86_64-apple-darwin.tar.gz`
- `procwatch-v<version>-aarch64-unknown-linux-gnu.tar.gz`
- `procwatch-v<version>-x86_64-unknown-linux-gnu.tar.gz`
- `procwatch-v<version>-x86_64-pc-windows-msvc.zip`
- `procwatch-v<version>-checksums.txt`

## Homebrew

The Homebrew Formula is published to the shared personal tap [`backrunner/homebrew-tap`](https://github.com/backrunner/homebrew-tap) at `Formula/procwatch.rb`. Users can install with:

```sh
brew tap backrunner/tap
brew install backrunner/tap/procwatch
```

The formula builds from the tagged source archive, installs the Rust CLI, and places bundled runtime assets under Homebrew's `lib/procwatch` prefix. The release workflow regenerates `Formula/procwatch.rb` from the tag source checksum using `scripts/generate-homebrew-formula.sh` and pushes it to `backrunner/homebrew-tap` when `HOMEBREW_TAP_TOKEN` is configured.

## CI and release gates

CI and Release both call `.github/workflows/build.yml`. The native runner matrix is:

| Target | Runner | Archive |
| --- | --- | --- |
| Linux x64 | `ubuntu-22.04` | `tar.gz` |
| Linux ARM64 | `ubuntu-22.04-arm` | `tar.gz` |
| macOS Intel | `macos-15-intel` | `tar.gz` |
| macOS Apple Silicon | `macos-15` | `tar.gz` |
| Windows x64 | `windows-2022` | `zip` |

Linux binaries target glibc 2.35 and newer. Windows ARM64 and musl Linux binaries are not published; the npm wrapper rejects unsupported Windows architectures before downloading.

Each job installs Node support dependencies with `npm ci`, builds the committed JavaScript assets, runs Rust formatting/Clippy/tests with the lockfile, builds the release binary, and tests the extracted archive. Archive tests cover standalone start/stop, JS and TS configs/runtime, npm scripts, daemon autorestart and restore, concurrent starts, and cluster scale/reload. A packed npm test exercises version and channel validation, download extraction, checksum rejection, cache reuse, cleanup, installation across filesystem boundaries and development asset selection. Unix runners also test direct installation over a symlink in a temporary directory and execute `scripts/smoke.sh`.

The release tag must exactly match the workspace and all Node package versions. GitHub Actions verifies all five uploaded archives against the published checksum file before npm publication. The manual npm workflow and `scripts/publish-npm-local.ts` check the requested dist-tag against the version. The local script defaults to the matching tag and checks that all release files are listed. The workflows use GitHub OIDC trusted publishing. The npm package must trust the corresponding repository and workflow filename (`release.yml` and/or `npm.yml`).

Homebrew updates run in a separate job after the GitHub Release upload. A branch protection failure in that job does not block npm publishing. The repository must allow the workflow's bot to update the formula, or that change must be applied through the repository's normal review process.

`CI` supports `workflow_dispatch` for builds without publishing. A `v*` tag starts the gated release workflow. All new code and runtime assets must be committed before tagging; untracked local files are unavailable to CI.
