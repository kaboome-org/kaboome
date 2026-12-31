# Contributing to Kaboome
Thank you for your interest in contributing to our project!

## Pull Requests
We welcome pull requests from anyone. To make sure your pull request is accepted, please follow these guidelines:

Before submitting a pull request, please create an issue describing the bug you found, or the feature you want to add or improve.
Fork the repository and create a branch for your changes.
Write clean and well-structured code, and include appropriate comments and documentation.
Write a descriptive and concise commit message.
Submit your pull request.

## Development
Before submitting, please make sure that:
- `cargo fmt --all` leaves no changes,
- `cargo clippy --workspace --all-targets` reports no warnings,
- `cargo test --workspace` passes,
- `npx svelte-check` in `apps/desktop` reports no errors or warnings.

Never commit Google client files (`client_secret_*.json`), keys or tokens. The `.gitignore` covers the usual
locations, but please double-check.

## Releasing
Versions follow [SemVer](https://semver.org). While we are at 0.x, new features raise the minor version and
releases with fixes only raise the patch version. The rolling `nightly` pre-release is independent of this.

1. In a pull request, set the new version in every `Cargo.toml` (`crates/*`, `apps/desktop/src-tauri`),
   `tauri.conf.json` and `package.json`, and update both lock files (`cargo update --workspace`,
   `npm install --package-lock-only`). `node .github/scripts/changelog.mjs release 0.2.0` moves
   the entries from [changelog.d](changelog.d/README.md) to a section for that version in [CHANGELOG.md](CHANGELOG.md).
   Then edit that section: an introduction, the order, known limitations. `.github/scripts/release-notes.sh v0.2.0`
   checks all of this.
2. Once it is merged and the Build workflow on `main` is green, tag that merge commit and push the tag:
   `git tag -a v0.2.0 -m "Kaboome v0.2.0" <commit> && git push origin v0.2.0`.
   Before that, try its Android app in an emulator, as an update of the last release:
   `gh workflow run android-smoke.yml -f new=<ID of the Build run>` (about 6 minutes, screenshots in the artifact). It
   runs again by itself for the published release. It has no accounts, so it says nothing about sync or mail.
3. The Build workflow publishes the release with the notes from the changelog as soon as all desktop and Android
   builds are green. The iOS build is added when it is done. If a build never got a runner, use "Re-run failed
   jobs" on that run; the finished builds are kept. The release appears only once all files are uploaded and checked,
   and files that are out are never replaced (`.github/scripts/publish.mjs`). Then check that the release has all
   files, including `SHA256SUMS`: without it the Android app does not offer the update. The iOS build has a `.sha256`
   of its own.

**Release candidates** go the same way with a version like `0.2.0-rc.1` everywhere (manifests, lock files, a section
`[0.2.0-rc.1]` in the changelog) and the tag `v0.2.0-rc.1`. They are published as a pre-release and never as the latest
release, so the app offers them to nobody. Their build numbers rise up to the release (`.github/scripts/build-config.mjs`),
so each installs over the one before. For the release itself, move the notes of its candidates into one section by hand;
`changelog.mjs release` only takes what came after the last candidate, and stops if there is nothing.

A tag that does not match the versions fails before anything is built. Never move a tag that has been released.

## Issues
If you find a bug or have a feature request, please create an issue describing the problem or desired feature. 
Please include as much detail as possible, including steps to reproduce the issue, and any relevant code or screenshots.

## Code of Conduct
Please note that we have a Code of Conduct, and that we expect all contributors to follow it. 
You can find the full text of the Code of Conduct in the CODE_OF_CONDUCT.md file.

Thank you for helping to make Kaboome better!
