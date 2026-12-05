# Building and releasing NextCue

## Workflows

**CI** runs on pull requests, pushes to `main`/`master`, and manual dispatch. It checks the package version, runs the browser-companion tests, and runs Rust tests and clippy on macOS, Windows, and Ubuntu 22.04. Integration tests needing a downloaded speech model, a running Ollama, or a real AI account stay opt-in (`--ignored`).

**Package desktop** runs on pushes to `main`, matching `v*` tags, or manual dispatch. It checks the version and runs CI, then packages with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager): macOS ARM64 and x64 DMGs, a Windows x64 NSIS installer, and Linux x64 AppImage/deb packages. Builds upload `nextcue-*` workflow artifacts with 14-day retention. Linux packages use Ubuntu 22.04 as the build baseline.

Pushes to `main`, tag runs, and manual runs from `main` publish a GitHub prerelease for a version that has not been published yet. The workflow creates the version tag at the built commit, uploads all installers to a draft, and publishes only after every upload succeeds. Already published versions skip packaging; an interrupted run leaves a draft that a rerun can complete. Published release assets are never overwritten.

## Prepare a version

The version lives in one place: `version` under `[package]` in `Cargo.toml`. After changing it, refresh `Cargo.lock` with `cargo check`, then validate:

```sh
node scripts/check-release-version.mjs
cargo test
cargo clippy --all-targets
```

Commit and push to `main`; no manual tag is needed. You can also trigger a release with a matching tag (`git tag v0.2.0 && git push origin v0.2.0`). The workflow rejects tags that do not match `v` plus the package version.

## Package locally

```sh
cargo install cargo-packager --locked
cargo build --release
cargo packager --release --formats app        # or dmg on macOS
cargo packager --release --formats nsis       # Windows
cargo packager --release --formats appimage,deb   # Linux
```

Packaging settings are under `[package.metadata.packager]` in `Cargo.toml`. That includes the bundle identifier `com.nextcue.desktop`, which keeps 0.1 data and keychain entries. Icons come from `assets/icons`, the browser companion is bundled as a resource, `assets/macos/Info.plist` supplies the microphone and screen-recording usage descriptions, and `assets/macos/entitlements.plist` grants microphone access under the hardened runtime. Without either one, macOS blocks or terminates the app when it first opens the microphone. Creating a DMG scripts Finder, so run it from a normal desktop session or CI rather than a headless shell. Output goes to `target/release/packages`.

The Rust toolchain is pinned in `rust-toolchain.toml` (GPUI Kit 0.12 needs Rust 1.95 or newer); keep `.github/actions/setup-desktop/action.yml` in step with it.

## Signing and distribution

Preview packages are not production signed: macOS builds are ad-hoc signed and not notarized, and Windows installers are unsigned. For public distribution, configure a Developer ID certificate and notarization credentials for macOS and a code-signing certificate for Windows, following [cargo-packager's signing options](https://docs.crabnebula.dev/packager/). Keep credentials in GitHub Actions secrets and pass them only to the packaging step.

Confirm third-party license notices (including Lucide icons in `assets/icons/ui/LICENSE-LUCIDE`) and connected-provider distribution permissions before publishing. Commercial ChatGPT subscription sign-in requires provider approval as described in the user guide; the proprietary NextCue license does not grant third-party permissions.

## Repository setup

Enable GitHub Actions. Release creation uses the built-in `GITHUB_TOKEN` with `contents: write` only in the release job; CI and build jobs are read-only. Fork pull requests do not run the release job. Make the CI checks required in branch protection to enforce them before merging.

## Windows test startup

Windows CI uses `scripts/test-windows.ps1` to compile the Cargo test executables, embed a Common Controls v6 manifest with the Windows SDK's `mt.exe`, and then run the normal test suite. The test harness links the tray and dialog libraries, which need that manifest. GPUI embeds one in the application binary itself.
