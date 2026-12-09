# Fork releases and self-update removal

## Goal

Make this fork distributable as locally built releases while keeping the upstream version visible, and let users obtain upgrades by building or downloading a fork release instead of using an in-app updater.

## Background

- The current Herdr package version is the upstream-derived `0.9.5` in `Cargo.toml`; fork source commits may differ while retaining that base version.
- `hako` currently runs a Linux-only Rust/Zig development environment. Upstream supports Linux and macOS on x86_64/aarch64 and Windows on x86_64; Windows releases need the pinned ConPTY bundle.
- Application self-update affects startup, background checks, reload, CLI commands, release-note and menu presentation. Agent detection manifest and integration updates are separate features.
- Remote SSH bootstrap can download an upstream binary identified only by the same version; this would silently deploy upstream instead of this fork.

## Requirements and acceptance criteria

1. Adapt the supplied template into a local `release.sh` that produces versioned, checksummed fork artifacts with source-commit provenance and license information. It must reject unsafe overwrites and must not tag, publish, or push.
2. From one Linux host, use `hako` to cross-build Linux x86_64/aarch64, Windows x86_64, and macOS x86_64/aarch64; native Windows/macOS builds may remain available. Use statically linked application dependencies by default: musl for Linux and static MSVC CRT for Windows; system libraries remain required where the platform requires them. Support explicitly supplied SDKs and clearly report missing SDKs or license consent without accepting licenses implicitly.
3. Keep `Cargo.toml`'s upstream version as the application base version. Identify release builds as `<upstream>-fork.<source-sha>` and record the source commit in artifact names and metadata, without demanding an upstream version tag point at the fork commit. This distinguishes a fork process from an upstream process with the same base version.
4. Remove or disable all local application self-update entry points, background checks, channel-driven installation, and update-specific TUI prompts, including stale persisted state. Preserve wire compatibility and parsing of existing configuration. Keep agent manifest and integration update features operational.
5. Prevent remote bootstrap from fetching an upstream release merely because its version matches this fork. Preserve compatible installed remote hosts and safe explicit/local fork binary installation where supported; when a suitable fork binary is absent, provide actionable manual guidance.
6. Ensure fork releases carry a verifiable inventory and available license/notice materials for their locked dependencies and native components, with explicit missing-material reporting instead of claiming an incomplete inventory is complete.
7. Guard retained installer entry points against silently downloading upstream binaries while retaining the explicit Windows local-package path. Make verified Windows package acquisition safely retryable after an interrupted download.
8. Add focused regression coverage for the changed behavior and package safety. Run platform-appropriate syntax/lint, build and test checks available in the environment, and clearly report any platform runtime, SDK or network limitations.

## Out of scope

- Pushing, tagging, creating hosted releases, or changing upstream release channel manifests.
- Altering unrelated detection manifest updates, integration updates, and published endpoint wire formats.
- Claiming a macOS or Windows binary is entirely independent of the operating system's required system libraries.
